// Package dealpolls serves "Would you buy this?" polls (canvas artboard 11,
// /polls): a member posts a home and a question, everyone signed in votes
// Buy, Pass or Counter, and may say why in one line.
package dealpolls

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
)

// Answer is one of the poll's three fixed answers.
type Answer string

const (
	AnswerBuy     Answer = "buy"
	AnswerPass    Answer = "pass"
	AnswerCounter Answer = "counter"
)

// Valid reports whether answer is one of the three.
func (answer Answer) Valid() bool {
	return answer == AnswerBuy || answer == AnswerPass || answer == AnswerCounter
}

// Markets is the closed set of market codes a poll may be filed under, the
// web app's market menu.
var Markets = map[string]bool{"PHX": true, "AUS": true, "DFW": true, "IND": true, "LAS": true}

// Property is the home a poll asks about, as it was when the poll was
// posted.
type Property struct {
	ListingID     string // a /api/v1/listings id, or "" for a home not on the map
	Image         string
	ImageAlt      string
	Price         int
	OriginalPrice int // 0 when the price was never cut
	Specs         string
}

// Counts is how many people picked each answer.
type Counts struct {
	Buy     int
	Pass    int
	Counter int
}

// Without returns counts minus one vote for answer (the viewer's own), which
// is what the DealPoll component expects: it adds the viewer's pick itself.
func (counts Counts) Without(answer Answer) Counts {
	switch answer {
	case AnswerBuy:
		counts.Buy = max(0, counts.Buy-1)
	case AnswerPass:
		counts.Pass = max(0, counts.Pass-1)
	case AnswerCounter:
		counts.Counter = max(0, counts.Counter-1)
	}
	return counts
}

// Reason is one voter's "why", tagged with their answer.
type Reason struct {
	AccountID uuid.UUID
	Handle    string
	AvatarURL string
	Answer    Answer
	Text      string
	At        time.Time
}

// Poll is a poll as one viewer sees it.
type Poll struct {
	ID           uuid.UUID
	AuthorHandle string
	AuthorAvatar string
	Market       string
	Prompt       string
	Property     Property
	CreatedAt    time.Time
	ClosesAt     time.Time
	Counts       Counts // every vote, the viewer's included
	Mine         Answer // "" when the viewer hasn't voted (or is signed out)
	MyReason     string
	Reasons      []Reason // newest first, at most MaxReasons
}

// Closed reports whether voting has ended.
func (poll Poll) Closed(now time.Time) bool { return !now.Before(poll.ClosesAt) }

// DaysLeft is whole days until the poll closes, rounded up; 0 once closed.
func (poll Poll) DaysLeft(now time.Time) int {
	if poll.Closed(now) {
		return 0
	}
	left := poll.ClosesAt.Sub(now)
	return int((left + 24*time.Hour - 1) / (24 * time.Hour))
}

// NewPoll is what a member submits.
type NewPoll struct {
	Market   string
	Prompt   string
	Property Property
	Days     int // how long voting stays open, 1..MaxDays; 0 means DefaultDays
}

// PollRecord is a validated poll ready to insert.
type PollRecord struct {
	ID       uuid.UUID
	AuthorID uuid.UUID
	Market   string
	Prompt   string
	Property Property
	Created  time.Time
	Closes   time.Time
}

const (
	DefaultDays  = 3
	MaxDays      = 14
	MaxReasons   = 10
	DefaultLimit = 20
	MaxLimit     = 50
)

// Store persists polls and votes. viewer is uuid.Nil for a signed-out
// visitor.
type Store interface {
	List(ctx context.Context, viewer uuid.UUID, market string, limit int) ([]Poll, error)
	Get(ctx context.Context, viewer, id uuid.UUID) (Poll, error)
	Create(ctx context.Context, record PollRecord) error
	Delete(ctx context.Context, actor, id uuid.UUID) error
	Vote(ctx context.Context, actor, id uuid.UUID, answer Answer, at time.Time) error
	Unvote(ctx context.Context, actor, id uuid.UUID, at time.Time) error
	SetReason(ctx context.Context, actor, id uuid.UUID, text string, at time.Time) error
}

var (
	ErrNotFound       = errors.New("poll not found")
	ErrClosed         = errors.New("this poll has closed")
	ErrNoVote         = errors.New("vote before saying why")
	ErrProfileMissing = errors.New("pick a handle first")
	// ErrInvalid wraps every validation message; the message is written for
	// people and safe to return.
	ErrInvalid = errors.New("invalid poll")
)

type validationError struct{ message string }

func (err validationError) Error() string { return err.message }
func (err validationError) Unwrap() error { return ErrInvalid }

func invalid(message string) error { return validationError{message: message} }
