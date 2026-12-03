package indexvotes

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type memoryStore struct {
	ballots map[uuid.UUID]map[Scope]Answer
}

func newMemoryStore() *memoryStore {
	return &memoryStore{ballots: map[uuid.UUID]map[Scope]Answer{}}
}

func (store *memoryStore) Tallies(ctx context.Context, viewer uuid.UUID) (map[Scope]Tally, error) {
	tallies := map[Scope]Tally{}
	for account, scopes := range store.ballots {
		for scope, answer := range scopes {
			tally := tallies[scope]
			if answer == AnswerBuy {
				tally.Buy++
			} else {
				tally.Rent++
			}
			if account == viewer {
				tally.Mine = answer
			}
			tallies[scope] = tally
		}
	}
	return tallies, nil
}

func (store *memoryStore) Vote(ctx context.Context, actor uuid.UUID, scope Scope, answer Answer, at time.Time) error {
	if store.ballots[actor] == nil {
		store.ballots[actor] = map[Scope]Answer{}
	}
	store.ballots[actor][scope] = answer
	return nil
}

func (store *memoryStore) Unvote(ctx context.Context, actor uuid.UUID, scope Scope) error {
	delete(store.ballots[actor], scope)
	return nil
}

func TestCityVoteCountsTowardNationalTotal(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	ravi, dana := uuid.New(), uuid.New()
	_, _ = service.Vote(context.Background(), ravi, ScopePhoenix, AnswerBuy)
	tallies, err := service.Vote(context.Background(), dana, ScopeAustin, AnswerRent)
	if err != nil {
		t.Fatal(err)
	}
	if tallies[ScopePhoenix].Buy != 1 || tallies[ScopeAustin].Rent != 1 {
		t.Fatalf("city tallies = %+v", tallies)
	}
	if national := tallies[ScopeNational]; national.Buy != 1 || national.Rent != 1 || national.Mine != "" {
		t.Fatalf("national = %+v", national)
	}
}

func TestNationalVoteIsTheViewersOwnNationalAnswer(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	ravi := uuid.New()
	tallies, _ := service.Vote(context.Background(), ravi, ScopeNational, AnswerBuy)
	if national := tallies[ScopeNational]; national.Buy != 1 || national.Mine != AnswerBuy {
		t.Fatalf("national = %+v", national)
	}
}

func TestChangingAVoteReplacesIt(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	ravi := uuid.New()
	_, _ = service.Vote(context.Background(), ravi, ScopePhoenix, AnswerBuy)
	tallies, _ := service.Vote(context.Background(), ravi, ScopePhoenix, AnswerRent)
	if phoenix := tallies[ScopePhoenix]; phoenix.Buy != 0 || phoenix.Rent != 1 || phoenix.Mine != AnswerRent {
		t.Fatalf("phoenix = %+v", phoenix)
	}
}

func TestUnvoteTakesTheVoteBack(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	ravi := uuid.New()
	_, _ = service.Vote(context.Background(), ravi, ScopePhoenix, AnswerBuy)
	tallies, _ := service.Unvote(context.Background(), ravi, ScopePhoenix)
	if phoenix := tallies[ScopePhoenix]; phoenix.Buy != 0 || phoenix.Mine != "" {
		t.Fatalf("phoenix = %+v", phoenix)
	}
}

func TestEveryScopeIsPresentEvenWithNoVotes(t *testing.T) {
	tallies, _ := NewIndexVoteService(newMemoryStore()).Tallies(context.Background(), uuid.Nil)
	if len(tallies) != len(AllScopes) {
		t.Fatalf("scopes = %d, want %d", len(tallies), len(AllScopes))
	}
}

func TestVoteRejectsUnknownScopeAndAnswer(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	if _, err := service.Vote(context.Background(), uuid.New(), "NYC", AnswerBuy); err == nil {
		t.Fatal("unknown scope accepted")
	}
	if _, err := service.Vote(context.Background(), uuid.New(), ScopePhoenix, "pass"); err == nil {
		t.Fatal("unknown answer accepted")
	}
}

func TestVoteNormalisesCaseAndSpace(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	tallies, err := service.Vote(context.Background(), uuid.New(), " phx ", " BUY ")
	if err != nil || tallies[ScopePhoenix].Buy != 1 {
		t.Fatalf("tallies = %+v, err = %v", tallies[ScopePhoenix], err)
	}
}

func TestHTTPReadsArePublicAndWritesNeedASession(t *testing.T) {
	service := NewIndexVoteService(newMemoryStore())
	voter := uuid.New()
	_, _ = service.Vote(context.Background(), voter, ScopePhoenix, AnswerBuy)

	handler := NewHTTPHandler(service)
	mux := http.NewServeMux()
	handler.PublicRoutes(mux)
	handler.Routes(mux)

	request := httptest.NewRequest(http.MethodGet, "/api/v1/index-votes", nil)
	request = request.WithContext(accounts.WithUserID(context.Background(), voter))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	var body struct {
		Scopes map[string]tallyView `json:"scopes"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Scopes["PHX"].Mine != AnswerBuy || body.Scopes["US"].Buy != 1 {
		t.Fatalf("signed-in scopes = %+v", body.Scopes)
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/index-votes", nil))
	_ = json.NewDecoder(response.Body).Decode(&body)
	if body.Scopes["PHX"].Mine != "" || body.Scopes["PHX"].Buy != 1 {
		t.Fatalf("signed-out scopes = %+v", body.Scopes)
	}

	response = httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodPut, "/api/v1/index-votes/PHX", strings.NewReader(`{"answer":"buy"}`)))
	if response.Code != http.StatusUnauthorized {
		t.Fatalf("signed-out vote status = %d", response.Code)
	}
}
