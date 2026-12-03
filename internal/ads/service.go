package ads

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/google/uuid"
)

var (
	ErrInvalidAd     = errors.New("invalid ad")
	ErrInvalidTopUp  = errors.New("invalid top-up")
	ErrInvalidTopic  = errors.New("invalid topic")
	ErrInvalidStatus = errors.New("invalid status change")
	ErrNotFound      = errors.New("ad not found")
	ErrTooManyAds    = errors.New("too many ads")
)

var advertiserStatusChanges = map[AdStatus][]AdStatus{
	StatusPaused: {StatusActive},
	StatusActive: {StatusPaused},
}

type AdService struct {
	store    Store
	checkout TopUpCheckout
	now      func() time.Time
	newID    func() uuid.UUID
}

func NewAdService(store Store, checkout TopUpCheckout) *AdService {
	return &AdService{store: store, checkout: checkout, now: time.Now, newID: uuid.New}
}

func ParseTopic(value string) (Topic, error) {
	topic := Topic(strings.ToLower(strings.TrimSpace(value)))
	switch topic {
	case TopicNews, TopicListings, TopicForums:
		return topic, nil
	}
	return "", fmt.Errorf("%w: topic must be news, listings or forums", ErrInvalidTopic)
}

func validateAdInput(input NewAd) (NewAd, error) {
	topic, err := ParseTopic(string(input.Topic))
	if err != nil {
		return NewAd{}, fmt.Errorf("%w: %w", ErrInvalidAd, err)
	}
	cleaned := NewAd{
		Headline: strings.TrimSpace(input.Headline),
		Body:     strings.TrimSpace(input.Body),
		CTA:      strings.TrimSpace(input.CTA),
		URL:      strings.TrimSpace(input.URL),
		Topic:    topic,
	}
	checks := []struct {
		name  string
		value string
		max   int
	}{
		{"headline", cleaned.Headline, MaxHeadlineLength},
		{"body", cleaned.Body, MaxBodyLength},
		{"button label", cleaned.CTA, MaxCTALength},
	}
	for _, check := range checks {
		if length := utf8.RuneCountInString(check.value); length == 0 || length > check.max {
			return NewAd{}, fmt.Errorf("%w: %s must be 1 to %d characters", ErrInvalidAd, check.name, check.max)
		}
	}
	if !isHTTPSURL(cleaned.URL) {
		return NewAd{}, fmt.Errorf("%w: link must be a full https address", ErrInvalidAd)
	}
	return cleaned, nil
}

func isHTTPSURL(value string) bool {
	if len(value) > MaxURLLength {
		return false
	}
	parsed, err := url.Parse(value)
	return err == nil && parsed.Scheme == "https" && parsed.Host != "" && parsed.User == nil
}

func validateTopUpAmount(amountCents int64) error {
	if !slices.Contains(TopUpAmountsCents, amountCents) {
		return fmt.Errorf("%w: choose one of the offered amounts", ErrInvalidTopUp)
	}
	return nil
}

func (service *AdService) CreateAd(ctx context.Context, accountID uuid.UUID, input NewAd) (Ad, error) {
	cleaned, err := validateAdInput(input)
	if err != nil {
		return Ad{}, err
	}
	ad := Ad{
		ID:        service.newID(),
		AccountID: accountID,
		Headline:  cleaned.Headline,
		Body:      cleaned.Body,
		CTA:       cleaned.CTA,
		URL:       cleaned.URL,
		Topic:     cleaned.Topic,
		Status:    StatusPending,
		CreatedAt: service.now(),
	}
	if err := service.store.CreateAd(ctx, ad); err != nil {
		return Ad{}, fmt.Errorf("create ad: %w", err)
	}
	return ad, nil
}

func (service *AdService) Dashboard(ctx context.Context, accountID uuid.UUID) (Dashboard, error) {
	ads, err := service.store.AdsForAccount(ctx, accountID, MaxAccountAds)
	if err != nil {
		return Dashboard{}, fmt.Errorf("list ads: %w", err)
	}
	balance, err := service.store.BalanceCents(ctx, accountID)
	if err != nil {
		return Dashboard{}, fmt.Errorf("read ad balance: %w", err)
	}
	return Dashboard{Ads: ads, BalanceCents: balance}, nil
}

func (service *AdService) ChangeStatus(ctx context.Context, accountID, adID uuid.UUID, to AdStatus) error {
	from, allowed := advertiserStatusChanges[to]
	if !allowed {
		return fmt.Errorf("%w: ads can only be paused or resumed", ErrInvalidStatus)
	}
	changed, err := service.store.ChangeOwnStatus(ctx, accountID, adID, from, to)
	if err != nil {
		return fmt.Errorf("change ad status: %w", err)
	}
	if !changed {
		return ErrNotFound
	}
	return nil
}

func (service *AdService) StartTopUp(ctx context.Context, accountID uuid.UUID, amountCents int64, returnBaseURL string) (string, error) {
	if err := validateTopUpAmount(amountCents); err != nil {
		return "", err
	}
	return service.checkout.StartAdTopUp(ctx, accountID, amountCents, returnBaseURL, service.newID().String())
}

func (service *AdService) CreditTopUp(ctx context.Context, accountID uuid.UUID, stripeSessionID string, amountCents int64) error {
	if amountCents <= 0 || stripeSessionID == "" {
		return fmt.Errorf("%w: amount and session are required", ErrInvalidTopUp)
	}
	return service.store.CreditTopUp(ctx, service.newID(), accountID, stripeSessionID, amountCents)
}

func (service *AdService) Pending(ctx context.Context, actor uuid.UUID) ([]Ad, error) {
	return service.store.PendingAds(ctx, actor, MaxPendingAds)
}

func (service *AdService) Review(ctx context.Context, actor, adID uuid.UUID, decision Decision) error {
	target, err := statusForDecision(decision)
	if err != nil {
		return err
	}
	changed, err := service.store.Review(ctx, actor, adID, target)
	if err != nil {
		return fmt.Errorf("review ad: %w", err)
	}
	if !changed {
		return ErrNotFound
	}
	return nil
}

func statusForDecision(decision Decision) (AdStatus, error) {
	switch decision {
	case DecisionApprove:
		return StatusActive, nil
	case DecisionReject:
		return StatusRejected, nil
	}
	return "", fmt.Errorf("%w: decision must be approve or reject", ErrInvalidStatus)
}

func (service *AdService) Serve(ctx context.Context, topic Topic) (*Ad, error) {
	ad, err := service.store.ServeAd(ctx, topic, PriceCentsPerView)
	if err != nil || ad == nil {
		return nil, err
	}
	if err := service.store.RecordEvent(ctx, service.newID(), ad.ID, EventImpression); err != nil {
		return nil, fmt.Errorf("record impression: %w", err)
	}
	return ad, nil
}

func (service *AdService) Click(ctx context.Context, adID uuid.UUID) (string, error) {
	target, err := service.store.ActiveAdURL(ctx, adID)
	if err != nil {
		return "", err
	}
	if err := service.store.RecordEvent(ctx, service.newID(), adID, EventClick); err != nil {
		return "", fmt.Errorf("record click: %w", err)
	}
	return target, nil
}
