package dealpolls

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

// memoryStore is an in-memory Store that follows the same rules as the
// Postgres one (one vote each, closed polls refuse votes, a changed answer
// drops its reason).
type memoryStore struct {
	polls    map[uuid.UUID]*Poll
	votes    map[uuid.UUID]map[uuid.UUID]*Reason // poll -> account -> vote
	profiles map[uuid.UUID]string
}

func newMemoryStore() *memoryStore {
	return &memoryStore{polls: map[uuid.UUID]*Poll{}, votes: map[uuid.UUID]map[uuid.UUID]*Reason{}, profiles: map[uuid.UUID]string{}}
}

func (store *memoryStore) view(viewer uuid.UUID, poll Poll) Poll {
	poll.Counts = Counts{}
	poll.Mine, poll.MyReason, poll.Reasons = "", "", nil
	for account, vote := range store.votes[poll.ID] {
		switch vote.Answer {
		case AnswerBuy:
			poll.Counts.Buy++
		case AnswerPass:
			poll.Counts.Pass++
		case AnswerCounter:
			poll.Counts.Counter++
		}
		if account == viewer {
			poll.Mine, poll.MyReason = vote.Answer, vote.Text
		}
		if vote.Text != "" {
			poll.Reasons = append(poll.Reasons, *vote)
		}
	}
	return poll
}

func (store *memoryStore) List(ctx context.Context, viewer uuid.UUID, market string, limit int) ([]Poll, error) {
	var result []Poll
	for _, poll := range store.polls {
		if market == "" || poll.Market == market {
			result = append(result, store.view(viewer, *poll))
		}
	}
	return result, nil
}

func (store *memoryStore) Get(ctx context.Context, viewer, id uuid.UUID) (Poll, error) {
	poll, ok := store.polls[id]
	if !ok {
		return Poll{}, ErrNotFound
	}
	return store.view(viewer, *poll), nil
}

func (store *memoryStore) Create(ctx context.Context, record PollRecord) error {
	handle, ok := store.profiles[record.AuthorID]
	if !ok {
		return ErrProfileMissing
	}
	store.polls[record.ID] = &Poll{ID: record.ID, AuthorHandle: handle, Market: record.Market, Prompt: record.Prompt,
		Property: record.Property, CreatedAt: record.Created, ClosesAt: record.Closes}
	return nil
}

func (store *memoryStore) Delete(ctx context.Context, actor, id uuid.UUID) error {
	delete(store.polls, id)
	return nil
}

func (store *memoryStore) open(id uuid.UUID, at time.Time) error {
	poll, ok := store.polls[id]
	if !ok {
		return ErrNotFound
	}
	if !at.Before(poll.ClosesAt) {
		return ErrClosed
	}
	return nil
}

func (store *memoryStore) Vote(ctx context.Context, actor, id uuid.UUID, answer Answer, at time.Time) error {
	if err := store.open(id, at); err != nil {
		return err
	}
	if store.votes[id] == nil {
		store.votes[id] = map[uuid.UUID]*Reason{}
	}
	vote := store.votes[id][actor]
	if vote == nil {
		vote = &Reason{AccountID: actor, Handle: store.profiles[actor]}
		store.votes[id][actor] = vote
	}
	if vote.Answer != answer {
		vote.Text = ""
	}
	vote.Answer = answer
	return nil
}

func (store *memoryStore) Unvote(ctx context.Context, actor, id uuid.UUID, at time.Time) error {
	if err := store.open(id, at); err != nil {
		return err
	}
	delete(store.votes[id], actor)
	return nil
}

func (store *memoryStore) SetReason(ctx context.Context, actor, id uuid.UUID, text string, at time.Time) error {
	if err := store.open(id, at); err != nil {
		return err
	}
	vote := store.votes[id][actor]
	if vote == nil {
		return ErrNoVote
	}
	vote.Text = text
	return nil
}

func newTestService() (*Service, *memoryStore, *time.Time) {
	store := newMemoryStore()
	service := NewService(store)
	now := time.Date(2026, 11, 15, 12, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }
	return service, store, &now
}

func validPoll() NewPoll {
	return NewPoll{
		Market: "phx",
		Prompt: " Would you buy this? Seller cut $12.5k. ",
		Property: Property{
			ListingID: "12-Main-St,-Mesa,-AZ-85201", Image: "https://example.com/house.jpg", ImageAlt: "Ranch house",
			Price: 412500, OriginalPrice: 425000, Specs: "3 bd · 2 ba · Mesa",
		},
	}
}

func TestPollLifecycle(t *testing.T) {
	service, store, now := newTestService()
	ctx := context.Background()
	author, voter := uuid.New(), uuid.New()
	store.profiles[author], store.profiles[voter] = "dana_flips", "ravi_fourplex"

	poll, err := service.Create(ctx, author, validPoll())
	if err != nil {
		t.Fatal(err)
	}
	if poll.Market != "PHX" || poll.Prompt != "Would you buy this? Seller cut $12.5k." || poll.DaysLeft(*now) != DefaultDays {
		t.Fatalf("poll = %+v", poll)
	}

	if _, err := service.SetReason(ctx, voter, poll.ID, "Negative cash flow."); !errors.Is(err, ErrNoVote) {
		t.Fatalf("reason before vote: err = %v, want ErrNoVote", err)
	}
	poll, err = service.Vote(ctx, voter, poll.ID, "PASS")
	if err != nil {
		t.Fatal(err)
	}
	if poll.Mine != AnswerPass || poll.Counts.Pass != 1 {
		t.Fatalf("after vote: %+v", poll)
	}
	if poll, err = service.SetReason(ctx, voter, poll.ID, "  Negative   cash flow. "); err != nil || poll.MyReason != "Negative cash flow." {
		t.Fatalf("reason: %v %q", err, poll.MyReason)
	}

	// Changing the answer drops a reason written for the old one.
	poll, _ = service.Vote(ctx, voter, poll.ID, AnswerCounter)
	if poll.MyReason != "" || poll.Counts.Counter != 1 || poll.Counts.Pass != 0 {
		t.Fatalf("after change: %+v", poll)
	}

	poll, _ = service.Unvote(ctx, voter, poll.ID)
	if poll.Mine != "" || poll.Counts.Counter != 0 {
		t.Fatalf("after unvote: %+v", poll)
	}

	*now = now.Add(DefaultDays * 24 * time.Hour)
	if _, err := service.Vote(ctx, voter, poll.ID, AnswerBuy); !errors.Is(err, ErrClosed) {
		t.Fatalf("closed: err = %v, want ErrClosed", err)
	}
}

func TestCreateValidation(t *testing.T) {
	cases := map[string]func(*NewPoll){
		"market":       func(p *NewPoll) { p.Market = "NYC" },
		"empty prompt": func(p *NewPoll) { p.Prompt = "  " },
		"long prompt":  func(p *NewPoll) { p.Prompt = strings.Repeat("a", 281) },
		"no price":     func(p *NewPoll) { p.Property.Price = 0 },
		"cut":          func(p *NewPoll) { p.Property.OriginalPrice = 1 },
		"image":        func(p *NewPoll) { p.Property.Image = "javascript:alert(1)" },
		"days":         func(p *NewPoll) { p.Days = 15 },
	}
	for name, mutate := range cases {
		t.Run(name, func(t *testing.T) {
			service, store, _ := newTestService()
			author := uuid.New()
			store.profiles[author] = "dana"
			input := validPoll()
			mutate(&input)
			if _, err := service.Create(context.Background(), author, input); !errors.Is(err, ErrInvalid) {
				t.Fatalf("err = %v, want ErrInvalid", err)
			}
		})
	}
}

func TestVoteRejectsUnknownAnswer(t *testing.T) {
	service, _, _ := newTestService()
	if _, err := service.Vote(context.Background(), uuid.New(), uuid.New(), "maybe"); !errors.Is(err, ErrInvalid) {
		t.Fatalf("err = %v", err)
	}
}

func TestCountsWithout(t *testing.T) {
	counts := Counts{Buy: 3, Pass: 0, Counter: 1}
	if got := counts.Without(AnswerBuy); got != (Counts{Buy: 2, Counter: 1}) {
		t.Fatalf("Without(buy) = %+v", got)
	}
	if got := counts.Without(AnswerPass); got.Pass != 0 {
		t.Fatalf("never below zero: %+v", got)
	}
	if got := counts.Without(""); got != counts {
		t.Fatalf("no vote changes nothing: %+v", got)
	}
}

func TestHTTPCountsLeaveOutTheViewersVote(t *testing.T) {
	service, store, _ := newTestService()
	author, voter := uuid.New(), uuid.New()
	store.profiles[author], store.profiles[voter] = "dana", "ravi"
	poll, _ := service.Create(context.Background(), author, validPoll())
	_, _ = service.Vote(context.Background(), author, poll.ID, AnswerBuy)
	_, _ = service.Vote(context.Background(), voter, poll.ID, AnswerBuy)

	handler := NewHTTPHandler(service)
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)

	request := httptest.NewRequest(http.MethodGet, "/api/v1/deal-polls/"+poll.ID.String(), nil)
	request = request.WithContext(accounts.WithUserID(context.Background(), voter))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	var body struct {
		Poll pollView `json:"poll"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Poll.Pick != AnswerBuy || body.Poll.Counts.Buy != 1 || body.Poll.DaysLeft != 3 || body.Poll.Verified {
		t.Fatalf("view = %+v", body.Poll)
	}

	// Signed out: both votes counted, no pick.
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/deal-polls/"+poll.ID.String(), nil))
	_ = json.NewDecoder(response.Body).Decode(&body)
	if body.Poll.Pick != "" || body.Poll.Counts.Buy != 2 {
		t.Fatalf("signed-out view = %+v", body.Poll)
	}

	// Writes need a session.
	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodPut, "/api/v1/deal-polls/"+poll.ID.String()+"/vote", strings.NewReader(`{"answer":"buy"}`)))
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out vote status = %d", response.Code)
	}
}
