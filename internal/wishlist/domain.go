package wishlist

import (
	"context"
	"errors"
	"time"

	"github.com/google/uuid"
)

type Market string

const (
	MarketPhoenix      Market = "PHX"
	MarketAustin       Market = "AUS"
	MarketDallas       Market = "DFW"
	MarketIndianapolis Market = "IND"
	MarketLasVegas     Market = "LAS"
)

var AllMarkets = []Market{MarketPhoenix, MarketAustin, MarketDallas, MarketIndianapolis, MarketLasVegas}

const (
	MaxItems         = 200
	maxListingIDRune = 200
	maxTitleRunes    = 200
	maxSpecsRunes    = 120
	maxImageBytes    = 2048
)

type Item struct {
	ListingID string
	Market    Market
	Title     string
	Specs     string
	Image     string
	Price     int
	SavedAt   time.Time
}

type Store interface {
	List(ctx context.Context, actor uuid.UUID) ([]Item, error)
	Save(ctx context.Context, actor uuid.UUID, item Item, limit int) error
	Remove(ctx context.Context, actor uuid.UUID, listingID string) error
}

var (
	ErrInvalid = errors.New("invalid wishlist item")
	ErrFull    = errors.New("wishlist is full")
)

type validationError struct{ message string }

func (err validationError) Error() string { return err.message }
func (err validationError) Unwrap() error { return ErrInvalid }
