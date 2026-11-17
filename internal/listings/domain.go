// Package listings serves homes for sale for the web app's map. Each search
// merges two sources: houses members post themselves (app.listings) and
// active for-sale listings from RentCast's public-records API. Every listing
// carries a link to where it is actually listed (Zillow, Redfin, ...).
package listings

import (
	"context"
	"errors"
	"io"
	"strings"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
	"github.com/google/uuid"
)

// T Y P E S --------------------------------------- //

// Code is a market's short code, the same codes the web app's market menu
// uses ("PHX").
type Code string

// Market is one metro the map searches, laid around Center.
type Market struct {
	Code      Code
	Name      string
	Latitude  float64
	Longitude float64
}

// Markets is the closed set of markets the map covers. Each center matches
// the web map's area, which is 9 km across.
var Markets = map[Code]Market{
	"PHX": {Code: "PHX", Name: "Phoenix", Latitude: 33.4152, Longitude: -111.8315},
	"AUS": {Code: "AUS", Name: "Austin", Latitude: 30.2672, Longitude: -97.7431},
	"DFW": {Code: "DFW", Name: "Dallas–Fort Worth", Latitude: 32.7767, Longitude: -96.7970},
	"IND": {Code: "IND", Name: "Indianapolis", Latitude: 39.7684, Longitude: -86.1581},
	"LAS": {Code: "LAS", Name: "Las Vegas", Latitude: 36.1699, Longitude: -115.1398},
}

// SearchRadiusMiles keeps a search inside the web map's 9 km-wide area
// (half of 9 km is about 2.8 miles).
const SearchRadiusMiles = 2.8

// Source says where a listing came from.
type Source string

const (
	SourceMember   Source = "member"
	SourceRentCast Source = "rentcast"
)

// Poster is who a listing is shown under: a member's profile, or the
// listing agent / office for a third-party listing.
type Poster struct {
	Name      string
	Handle    string // members only
	AvatarURL string
	Meta      string
}

// Listing is one home for sale, from either source.
type Listing struct {
	ID            string // a UUID for member listings, RentCast's id otherwise
	Source        Source
	Market        Code
	Title         string
	Address       string
	City          string
	State         string
	ZipCode       string
	Latitude      float64
	Longitude     float64
	Price         int
	OriginalPrice int // 0 when the price was never cut
	Bedrooms      int
	Bathrooms     float64
	SquareFeet    int
	LotSquareFeet int
	PropertyType  string
	Units         int // 0 when unknown
	ListedAt      time.Time
	RentEstimate  int
	ListingURL    string
	ListingSite   string
	ImageKey      string
	PostedBy      Poster
}

// DaysListed is how long the home has been listed as of now.
func (listing Listing) DaysListed(now time.Time) int {
	if listing.ListedAt.IsZero() || now.Before(listing.ListedAt) {
		return 0
	}
	return int(now.Sub(listing.ListedAt).Hours() / 24)
}

// NewListing is what a member submits.
type NewListing struct {
	Market        Code
	Title         string
	Address       string
	City          string
	State         string
	ZipCode       string
	Latitude      float64
	Longitude     float64
	Price         int
	OriginalPrice int
	Bedrooms      int
	Bathrooms     float64
	SquareFeet    int
	PropertyType  string
	Units         int
	RentEstimate  int
	ListingURL    string
	ImageKey      string
}

type PropertyDraft struct {
	Market       Code
	Title        string
	Address      string
	City         string
	State        string
	ZipCode      string
	Latitude     float64
	Longitude    float64
	Price        int
	Bedrooms     int
	Bathrooms    float64
	SquareFeet   int
	PropertyType string
	Units        int
	RentEstimate int
	ListingURL   string
	ListingSite  string
}

type PhotoReader interface {
	GetObject(ctx context.Context, key string) (io.ReadCloser, uploads.ContentType, error)
}

const (
	MarketReachMiles    = 60
	lookupQueryMaxBytes = 2048
)

type ListingRecord struct {
	ID       uuid.UUID
	AuthorID uuid.UUID
	NewListing
	CreatedAt time.Time
}

// PropertyTypes is the closed set a member may pick, RentCast's own names.
var PropertyTypes = map[string]bool{
	"Single Family": true,
	"Condo":         true,
	"Townhouse":     true,
	"Manufactured":  true,
	"Multi-Family":  true,
	"Land":          true,
}

// I N T E R F A C E S ----------------------------- //

// SaleSource is a third-party feed of active for-sale listings.
type SaleSource interface {
	SaleListings(ctx context.Context, market Market, limit int) ([]Listing, error)
	SaleListing(ctx context.Context, id string) (Listing, error)
	RentEstimate(ctx context.Context, listing Listing) (int, error)
	LookupAddress(ctx context.Context, address string) (Listing, error)
}

// MemberStore persists member-posted listings.
type MemberStore interface {
	ListByMarket(ctx context.Context, market Code, limit int) ([]Listing, error)
	Get(ctx context.Context, id uuid.UUID) (Listing, error)
	Create(ctx context.Context, record ListingRecord) error
	Delete(ctx context.Context, actor, id uuid.UUID) error
}

// E R R O R S ------------------------------------- //

var (
	ErrUnknownMarket     = errors.New("unknown market")
	ErrNotFound          = errors.New("listing not found")
	ErrProfileMissing    = errors.New("pick a handle before posting a listing")
	ErrInvalidListing    = errors.New("invalid listing")
	ErrLookupUnavailable = errors.New("address lookup is not available right now")
)

type validationError struct{ message string }

func (err validationError) Error() string { return err.message }
func (err validationError) Unwrap() error { return ErrInvalidListing }

func invalid(message string) error { return validationError{message: message} }

// ParseCode turns a code from a request into a known Market.
func ParseCode(value string) (Market, error) {
	market, ok := Markets[Code(strings.ToUpper(strings.TrimSpace(value)))]
	if !ok {
		return Market{}, ErrUnknownMarket
	}
	return market, nil
}
