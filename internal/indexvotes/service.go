package indexvotes

import (
	"context"
	"strings"
	"time"

	"github.com/google/uuid"
)

type IndexVoteService struct {
	store Store
	now   func() time.Time
}

func NewIndexVoteService(store Store) *IndexVoteService {
	return &IndexVoteService{store: store, now: time.Now}
}

func (service *IndexVoteService) Tallies(ctx context.Context, viewer uuid.UUID) (map[Scope]Tally, error) {
	stored, err := service.store.Tallies(ctx, viewer)
	if err != nil {
		return nil, err
	}
	return withNationalTotal(stored), nil
}

func (service *IndexVoteService) Vote(ctx context.Context, actor uuid.UUID, scope Scope, answer Answer) (map[Scope]Tally, error) {
	scope, answer, err := validateVoteInput(scope, answer)
	if err != nil {
		return nil, err
	}
	if err := service.store.Vote(ctx, actor, scope, answer, service.now()); err != nil {
		return nil, err
	}
	return service.Tallies(ctx, actor)
}

func (service *IndexVoteService) Unvote(ctx context.Context, actor uuid.UUID, scope Scope) (map[Scope]Tally, error) {
	scope, err := validateScope(scope)
	if err != nil {
		return nil, err
	}
	if err := service.store.Unvote(ctx, actor, scope); err != nil {
		return nil, err
	}
	return service.Tallies(ctx, actor)
}

func validateScope(scope Scope) (Scope, error) {
	scope = Scope(strings.ToUpper(strings.TrimSpace(string(scope))))
	for _, known := range AllScopes {
		if scope == known {
			return scope, nil
		}
	}
	return "", validationError{message: "scope must be US or a market RealTalk covers"}
}

func validateAnswer(answer Answer) (Answer, error) {
	answer = Answer(strings.ToLower(strings.TrimSpace(string(answer))))
	if answer != AnswerBuy && answer != AnswerRent {
		return "", validationError{message: "answer must be buy or rent"}
	}
	return answer, nil
}

func validateVoteInput(scope Scope, answer Answer) (Scope, Answer, error) {
	scope, err := validateScope(scope)
	if err != nil {
		return "", "", err
	}
	answer, err = validateAnswer(answer)
	if err != nil {
		return "", "", err
	}
	return scope, answer, nil
}

func withNationalTotal(stored map[Scope]Tally) map[Scope]Tally {
	tallies := make(map[Scope]Tally, len(AllScopes))
	national := Tally{Mine: stored[ScopeNational].Mine}
	for _, scope := range AllScopes {
		tally := stored[scope]
		tallies[scope] = tally
		national.Buy += tally.Buy
		national.Rent += tally.Rent
	}
	tallies[ScopeNational] = national
	return tallies
}
