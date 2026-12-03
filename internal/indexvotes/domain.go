package indexvotes

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
)

type Scope string

const (
	ScopeNational Scope = "US"
	ScopePhoenix  Scope = "PHX"
	ScopeAustin   Scope = "AUS"
	ScopeDallas   Scope = "DFW"
	ScopeIndy     Scope = "IND"
	ScopeVegas    Scope = "LAS"
)

var AllScopes = []Scope{ScopeNational, ScopePhoenix, ScopeAustin, ScopeDallas, ScopeIndy, ScopeVegas}

type Answer string

const (
	AnswerBuy  Answer = "buy"
	AnswerRent Answer = "rent"
)

type Tally struct {
	Buy  int
	Rent int
	Mine Answer
}

type Store interface {
	Tallies(ctx context.Context, viewer uuid.UUID) (map[Scope]Tally, error)
	Vote(ctx context.Context, actor uuid.UUID, scope Scope, answer Answer, at time.Time) error
	Unvote(ctx context.Context, actor uuid.UUID, scope Scope) error
}

var ErrInvalid = errors.New("invalid index vote")

type validationError struct{ message string }

func (err validationError) Error() string { return err.message }
func (err validationError) Unwrap() error { return ErrInvalid }
