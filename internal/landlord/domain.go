// Package landlord serves the landlord tools (canvas artboard 12): property
// manager reviews (/managers), what members paid for landlord services
// (/prices), and deals a member shares with a partner by link (/share).
package landlord

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
)

// Markets is the closed set of market codes, the web app's market menu.
var Markets = map[string]bool{"PHX": true, "AUS": true, "DFW": true, "IND": true, "LAS": true}

// M A N A G E R S --------------------------------- //

// Ratings are a review's four 1-5 scores, or a manager's averages.
type Ratings struct {
	PaysOnTime     float64
	NoSurpriseFees float64
	AnswersFast    float64
	GoodTenants    float64
}

// Overall is the plain average of the four.
func (ratings Ratings) Overall() float64 {
	return (ratings.PaysOnTime + ratings.NoSurpriseFees + ratings.AnswersFast + ratings.GoodTenants) / 4
}

// Review is one member's review of a manager.
type Review struct {
	AuthorID   uuid.UUID
	Handle     string
	AvatarURL  string
	Ratings    Ratings
	Doors      int
	Months     int
	LateMonths int
	Body       string
	UpdatedAt  time.Time
}

// Manager is a property manager with its reviews rolled up.
type Manager struct {
	ID         uuid.UUID
	Market     string
	Name       string
	Area       string
	Fees       string
	Reviews    int
	Ratings    Ratings // averages; zero with no reviews
	Months     int     // total months reviewers have been with them
	LateMonths int     // of those, months the owner was paid late
	Featured   *Review // the newest review with words, if any
	Mine       *Review // the viewer's own review, if any
}

// NewManager is what a member submits to add a company.
type NewManager struct {
	Market string
	Name   string
	Area   string
	Fees   string
}

// NewReview is what a member submits to review a manager.
type NewReview struct {
	PaysOnTime     int
	NoSurpriseFees int
	AnswersFast    int
	GoodTenants    int
	Doors          int
	Months         int
	LateMonths     int
	Body           string
}

// P R I C E S ------------------------------------- //

// PricedService is a landlord service members report prices for.
type PricedService struct {
	ID    string
	Label string
}

// Services is the closed list, in the order the report shows them.
var Services = []PricedService{
	{"tenant-screening", "Tenant screening"},
	{"landlord-insurance", "Landlord insurance, yearly"},
	{"plumber-visit", "Plumber visit"},
	{"electrician-visit", "Electrician visit"},
	{"hvac-service", "HVAC service"},
	{"turnover-clean", "Turnover clean"},
	{"rekey", "Rekey"},
	{"lease-up-fee", "Lease-up fee"},
	{"eviction-filing", "Eviction filing"},
}

// MinReports is how many different members must report a service in a zip
// before its numbers show. The database enforces it too.
const MinReports = 3

// PriceLine is one service's aggregate in one zip, in whole dollars.
type PriceLine struct {
	Service string
	Median  int
	Low     int // 10th percentile
	High    int // 90th percentile
	Reports int // distinct members
	Latest  time.Time
}

// ZipSummary is a zip with at least one service to show.
type ZipSummary struct {
	Zip      string
	Services int
}

// PriceReport is one member's report.
type PriceReport struct {
	ID      uuid.UUID
	Author  uuid.UUID
	Zip     string
	Service string
	Amount  int
	PaidOn  time.Time
	Created time.Time
}

// S H A R E D   D E A L S ------------------------- //

// Line is one row of a shared deal's breakdown.
type Line struct {
	Label string `json:"label"`
	Value string `json:"value"`
}

// SharedDeal is a deal a member sends to a partner.
type SharedDeal struct {
	ID         uuid.UUID
	Token      string
	AuthorID   uuid.UUID
	SenderName string
	Phone      string
	Image      string
	ImageAlt   string
	Statement  string
	Breakdown  []Line
	Caption    string
	CreatedAt  time.Time
	ExpiresAt  time.Time
}

// NewSharedDeal is what a member submits.
type NewSharedDeal struct {
	SenderName string
	Phone      string
	Image      string
	ImageAlt   string
	Statement  string
	Breakdown  []Line
	Caption    string
}

// SharedDealTTL is how long a shared link works.
const SharedDealTTL = 30 * 24 * time.Hour

// S T O R E --------------------------------------- //

// Store persists every landlord tool. viewer is uuid.Nil when signed out.
type Store interface {
	ListManagers(ctx context.Context, viewer uuid.UUID, market string) ([]Manager, error)
	GetManager(ctx context.Context, viewer, id uuid.UUID) (Manager, error)
	CreateManager(ctx context.Context, actor, id uuid.UUID, input NewManager, at time.Time) error
	SaveReview(ctx context.Context, actor, managerID uuid.UUID, input NewReview, at time.Time) error
	DeleteReview(ctx context.Context, actor, managerID uuid.UUID) error

	PriceZips(ctx context.Context) ([]ZipSummary, error)
	PriceSummary(ctx context.Context, zip string) ([]PriceLine, error)
	CreatePriceReport(ctx context.Context, report PriceReport) error

	CreateSharedDeal(ctx context.Context, deal SharedDeal) error
	GetSharedDeal(ctx context.Context, token string) (SharedDeal, error)
	DeleteSharedDeal(ctx context.Context, actor uuid.UUID, token string) error
}

var (
	ErrNotFound       = errors.New("not found")
	ErrDuplicate      = errors.New("that company is already listed in this market")
	ErrProfileMissing = errors.New("pick a handle first")
	// ErrInvalid wraps every validation message; the message is written for
	// people and safe to return.
	ErrInvalid = errors.New("invalid request")
)

type validationError struct{ message string }

func (err validationError) Error() string { return err.message }
func (err validationError) Unwrap() error { return ErrInvalid }

func invalid(message string) error { return validationError{message: message} }
