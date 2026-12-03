package ads

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
)

type stubStore struct {
	created      []Ad
	served       *Ad
	events       []EventKind
	eventAdIDs   []uuid.UUID
	activeURL    string
	activeURLErr error
	changeResult bool
	changeFrom   []AdStatus
	changeTo     AdStatus
	reviewTo     AdStatus
	reviewResult bool
	credited     []int64
	eventErr     error
}

func (store *stubStore) CreateAd(_ context.Context, ad Ad) error {
	store.created = append(store.created, ad)
	return nil
}

func (store *stubStore) AdsForAccount(context.Context, uuid.UUID, int) ([]Ad, error) {
	return store.created, nil
}

func (store *stubStore) BalanceCents(context.Context, uuid.UUID) (int64, error) { return 4200, nil }

func (store *stubStore) ChangeOwnStatus(_ context.Context, _, _ uuid.UUID, from []AdStatus, to AdStatus) (bool, error) {
	store.changeFrom, store.changeTo = from, to
	return store.changeResult, nil
}

func (store *stubStore) PendingAds(context.Context, uuid.UUID, int) ([]Ad, error) { return nil, nil }

func (store *stubStore) Review(_ context.Context, _, _ uuid.UUID, to AdStatus) (bool, error) {
	store.reviewTo = to
	return store.reviewResult, nil
}

func (store *stubStore) ServeAd(context.Context, Topic, int64) (*Ad, error) { return store.served, nil }

func (store *stubStore) RecordEvent(_ context.Context, _, adID uuid.UUID, kind EventKind) error {
	if store.eventErr != nil {
		return store.eventErr
	}
	store.events = append(store.events, kind)
	store.eventAdIDs = append(store.eventAdIDs, adID)
	return nil
}

func (store *stubStore) ActiveAdURL(context.Context, uuid.UUID) (string, error) {
	return store.activeURL, store.activeURLErr
}

func (store *stubStore) CreditTopUp(_ context.Context, _, _ uuid.UUID, _ string, amountCents int64) error {
	store.credited = append(store.credited, amountCents)
	return nil
}

type stubCheckout struct {
	amounts []int64
	keys    []string
}

func (checkout *stubCheckout) StartAdTopUp(_ context.Context, _ uuid.UUID, amountCents int64, _, idempotencyKey string) (string, error) {
	checkout.amounts = append(checkout.amounts, amountCents)
	checkout.keys = append(checkout.keys, idempotencyKey)
	return "https://checkout.stripe.test/session", nil
}

func newTestService(store *stubStore, checkout *stubCheckout) *AdService {
	service := NewAdService(store, checkout)
	fixed := time.Date(2026, 12, 3, 12, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return fixed }
	service.newID = func() uuid.UUID { return uuid.MustParse("00000000-0000-0000-0000-000000000001") }
	return service
}

func validInput() NewAd {
	return NewAd{
		Headline: "Austin rentals, vetted",
		Body:     "Every landlord reviewed by members.",
		CTA:      "See homes",
		URL:      "https://example.com/austin",
		Topic:    TopicListings,
	}
}

func TestValidateAdInput(t *testing.T) {
	tests := []struct {
		name   string
		edit   func(*NewAd)
		failed bool
	}{
		{"valid", func(*NewAd) {}, false},
		{"trims spaces", func(input *NewAd) { input.Headline = "  Hello  " }, false},
		{"empty headline", func(input *NewAd) { input.Headline = "   " }, true},
		{"long headline", func(input *NewAd) { input.Headline = strings.Repeat("a", MaxHeadlineLength+1) }, true},
		{"long body", func(input *NewAd) { input.Body = strings.Repeat("a", MaxBodyLength+1) }, true},
		{"long button label", func(input *NewAd) { input.CTA = strings.Repeat("a", MaxCTALength+1) }, true},
		{"http link", func(input *NewAd) { input.URL = "http://example.com" }, true},
		{"javascript link", func(input *NewAd) { input.URL = "javascript:alert(1)" }, true},
		{"link with credentials", func(input *NewAd) { input.URL = "https://user:pass@example.com" }, true},
		{"link without host", func(input *NewAd) { input.URL = "https://" }, true},
		{"unknown topic", func(input *NewAd) { input.Topic = "podcasts" }, true},
		{"topic is case insensitive", func(input *NewAd) { input.Topic = "NEWS" }, false},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			input := validInput()
			test.edit(&input)
			cleaned, err := validateAdInput(input)
			if test.failed {
				if !errors.Is(err, ErrInvalidAd) {
					t.Fatalf("error = %v, want ErrInvalidAd", err)
				}
				return
			}
			if err != nil {
				t.Fatalf("unexpected error: %v", err)
			}
			if cleaned.Headline != strings.TrimSpace(cleaned.Headline) {
				t.Fatalf("headline not trimmed: %q", cleaned.Headline)
			}
		})
	}
}

func TestValidateAdInputDoesNotChangeItsArgument(t *testing.T) {
	input := validInput()
	input.Headline = "  padded  "
	if _, err := validateAdInput(input); err != nil {
		t.Fatal(err)
	}
	if input.Headline != "  padded  " {
		t.Fatalf("argument was mutated: %q", input.Headline)
	}
}

func TestCreateAdStartsPending(t *testing.T) {
	store := &stubStore{}
	service := newTestService(store, &stubCheckout{})
	account := uuid.New()

	ad, err := service.CreateAd(context.Background(), account, validInput())
	if err != nil {
		t.Fatal(err)
	}
	if ad.Status != StatusPending || ad.AccountID != account {
		t.Fatalf("ad = %+v, want pending for the account", ad)
	}
	if len(store.created) != 1 {
		t.Fatalf("stored %d ads, want 1", len(store.created))
	}
}

func TestStartTopUpOnlyAcceptsOfferedAmounts(t *testing.T) {
	tests := []struct {
		amount int64
		failed bool
	}{
		{2500, false},
		{25000, false},
		{0, true},
		{-2500, true},
		{3000, true},
		{1000000, true},
	}
	for _, test := range tests {
		checkout := &stubCheckout{}
		service := newTestService(&stubStore{}, checkout)
		_, err := service.StartTopUp(context.Background(), uuid.New(), test.amount, "https://realtalk.test")
		if test.failed {
			if !errors.Is(err, ErrInvalidTopUp) || len(checkout.amounts) != 0 {
				t.Fatalf("amount %d: error = %v, checkouts = %v", test.amount, err, checkout.amounts)
			}
			continue
		}
		if err != nil || len(checkout.amounts) != 1 || checkout.keys[0] == "" {
			t.Fatalf("amount %d: error = %v, checkouts = %v", test.amount, err, checkout.amounts)
		}
	}
}

func TestChangeStatus(t *testing.T) {
	tests := []struct {
		name     string
		to       AdStatus
		changed  bool
		wantErr  error
		wantFrom []AdStatus
	}{
		{"pause", StatusPaused, true, nil, []AdStatus{StatusActive}},
		{"resume", StatusActive, true, nil, []AdStatus{StatusPaused}},
		{"missing ad", StatusPaused, false, ErrNotFound, []AdStatus{StatusActive}},
		{"cannot approve own ad", StatusPending, false, ErrInvalidStatus, nil},
		{"cannot unreject", StatusRejected, false, ErrInvalidStatus, nil},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			store := &stubStore{changeResult: test.changed}
			service := newTestService(store, &stubCheckout{})
			err := service.ChangeStatus(context.Background(), uuid.New(), uuid.New(), test.to)
			if !errors.Is(err, test.wantErr) {
				t.Fatalf("error = %v, want %v", err, test.wantErr)
			}
			if len(store.changeFrom) != len(test.wantFrom) {
				t.Fatalf("from = %v, want %v", store.changeFrom, test.wantFrom)
			}
		})
	}
}

func TestReview(t *testing.T) {
	tests := []struct {
		decision Decision
		want     AdStatus
		wantErr  error
	}{
		{DecisionApprove, StatusActive, nil},
		{DecisionReject, StatusRejected, nil},
		{"maybe", "", ErrInvalidStatus},
	}
	for _, test := range tests {
		store := &stubStore{reviewResult: true}
		service := newTestService(store, &stubCheckout{})
		err := service.Review(context.Background(), uuid.New(), uuid.New(), test.decision)
		if !errors.Is(err, test.wantErr) || store.reviewTo != test.want {
			t.Fatalf("decision %q: error = %v, status = %q", test.decision, err, store.reviewTo)
		}
	}
}

func TestReviewMissingAd(t *testing.T) {
	service := newTestService(&stubStore{reviewResult: false}, &stubCheckout{})
	err := service.Review(context.Background(), uuid.New(), uuid.New(), DecisionApprove)
	if !errors.Is(err, ErrNotFound) {
		t.Fatalf("error = %v, want ErrNotFound", err)
	}
}

func TestServeRecordsOneImpression(t *testing.T) {
	adID := uuid.New()
	store := &stubStore{served: &Ad{ID: adID, Topic: TopicNews}}
	service := newTestService(store, &stubCheckout{})

	ad, err := service.Serve(context.Background(), TopicNews)
	if err != nil || ad == nil {
		t.Fatalf("ad = %v, error = %v", ad, err)
	}
	if len(store.events) != 1 || store.events[0] != EventImpression || store.eventAdIDs[0] != adID {
		t.Fatalf("events = %v for %v", store.events, store.eventAdIDs)
	}
}

func TestServeWithNoAdRecordsNothing(t *testing.T) {
	store := &stubStore{}
	service := newTestService(store, &stubCheckout{})

	ad, err := service.Serve(context.Background(), TopicNews)
	if err != nil || ad != nil || len(store.events) != 0 {
		t.Fatalf("ad = %v, error = %v, events = %v", ad, err, store.events)
	}
}

func TestServeFailsWhenImpressionCannotBeRecorded(t *testing.T) {
	store := &stubStore{served: &Ad{ID: uuid.New()}, eventErr: errors.New("database down")}
	service := newTestService(store, &stubCheckout{})

	ad, err := service.Serve(context.Background(), TopicNews)
	if err == nil || ad != nil {
		t.Fatalf("ad = %v, error = %v, want an error and no ad", ad, err)
	}
}

func TestClickRecordsThenReturnsLink(t *testing.T) {
	store := &stubStore{activeURL: "https://example.com/austin"}
	service := newTestService(store, &stubCheckout{})

	target, err := service.Click(context.Background(), uuid.New())
	if err != nil || target != "https://example.com/austin" {
		t.Fatalf("target = %q, error = %v", target, err)
	}
	if len(store.events) != 1 || store.events[0] != EventClick {
		t.Fatalf("events = %v, want one click", store.events)
	}
}

func TestClickOnInactiveAdRecordsNothing(t *testing.T) {
	store := &stubStore{activeURLErr: ErrNotFound}
	service := newTestService(store, &stubCheckout{})

	_, err := service.Click(context.Background(), uuid.New())
	if !errors.Is(err, ErrNotFound) || len(store.events) != 0 {
		t.Fatalf("error = %v, events = %v", err, store.events)
	}
}

func TestCreditTopUpRejectsEmptyInput(t *testing.T) {
	store := &stubStore{}
	service := newTestService(store, &stubCheckout{})

	if err := service.CreditTopUp(context.Background(), uuid.New(), "", 2500); !errors.Is(err, ErrInvalidTopUp) {
		t.Fatalf("empty session error = %v", err)
	}
	if err := service.CreditTopUp(context.Background(), uuid.New(), "cs_1", 0); !errors.Is(err, ErrInvalidTopUp) {
		t.Fatalf("zero amount error = %v", err)
	}
	if err := service.CreditTopUp(context.Background(), uuid.New(), "cs_1", 2500); err != nil || len(store.credited) != 1 {
		t.Fatalf("error = %v, credited = %v", err, store.credited)
	}
}

func TestSpentCentsFollowsViews(t *testing.T) {
	ad := Ad{Views: 1500, Clicks: 12}
	if ad.SpentCents() != 1500*PriceCentsPerView {
		t.Fatalf("spent = %d", ad.SpentCents())
	}
}
