package listings

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"strconv"
	"strings"
	"time"
)

// rentcastBaseURL is RentCast's API. Every call is one request against the
// account's monthly quota, so callers cache what it returns.
const rentcastBaseURL = "https://api.rentcast.io/v1"

// maxRentCastBytes bounds one response; 50 listings are well under this.
const maxRentCastBytes = 4 << 20

// Config holds RentCast's key. RENTCAST_API_KEY is optional: unset, the map
// shows member listings only.
type Config struct {
	APIKey string
}

// ConfigFromEnv reads RENTCAST_API_KEY.
func ConfigFromEnv() Config {
	return Config{APIKey: strings.TrimSpace(os.Getenv("RENTCAST_API_KEY"))}
}

// RentCastSource reads RentCast's sale-listings and rent-estimate endpoints.
type RentCastSource struct {
	apiKey     string
	baseURL    string
	httpClient *http.Client
}

// NewRentCastSource returns a source using cfg's key, or nil when there is
// no key (so the service knows to skip it).
func NewRentCastSource(cfg Config) *RentCastSource {
	if cfg.APIKey == "" {
		return nil
	}
	return &RentCastSource{
		apiKey:     cfg.APIKey,
		baseURL:    rentcastBaseURL,
		httpClient: &http.Client{Timeout: 15 * time.Second},
	}
}

// rentcastListing is the subset of RentCast's listing schema the map uses.
type rentcastListing struct {
	ID               string                     `json:"id"`
	FormattedAddress string                     `json:"formattedAddress"`
	AddressLine1     string                     `json:"addressLine1"`
	City             string                     `json:"city"`
	State            string                     `json:"state"`
	ZipCode          string                     `json:"zipCode"`
	Latitude         float64                    `json:"latitude"`
	Longitude        float64                    `json:"longitude"`
	PropertyType     string                     `json:"propertyType"`
	Bedrooms         float64                    `json:"bedrooms"`
	Bathrooms        float64                    `json:"bathrooms"`
	SquareFootage    float64                    `json:"squareFootage"`
	LotSize          float64                    `json:"lotSize"`
	Price            float64                    `json:"price"`
	ListedDate       string                     `json:"listedDate"`
	ListingAgent     *rentcastContact           `json:"listingAgent"`
	ListingOffice    *rentcastContact           `json:"listingOffice"`
	History          map[string]rentcastHistory `json:"history"`
}

type rentcastContact struct {
	Name string `json:"name"`
}

type rentcastHistory struct {
	Event      string  `json:"event"`
	Price      float64 `json:"price"`
	ListedDate string  `json:"listedDate"`
}

// SaleListings returns up to limit active listings within
// SearchRadiusMiles of market's center.
func (source *RentCastSource) SaleListings(ctx context.Context, market Market, limit int) ([]Listing, error) {
	query := url.Values{}
	query.Set("latitude", strconv.FormatFloat(market.Latitude, 'f', 6, 64))
	query.Set("longitude", strconv.FormatFloat(market.Longitude, 'f', 6, 64))
	query.Set("radius", strconv.FormatFloat(SearchRadiusMiles, 'f', 1, 64))
	query.Set("status", "Active")
	query.Set("limit", strconv.Itoa(limit))

	var raw []rentcastListing
	if err := source.get(ctx, "/listings/sale?"+query.Encode(), &raw); err != nil {
		return nil, fmt.Errorf("rentcast sale listings: %w", err)
	}
	result := make([]Listing, 0, len(raw))
	for _, item := range raw {
		if item.ID == "" || item.Price <= 0 || (item.Latitude == 0 && item.Longitude == 0) {
			continue
		}
		result = append(result, item.toListing(market.Code))
	}
	return result, nil
}

// SaleListing returns one listing by RentCast id.
func (source *RentCastSource) SaleListing(ctx context.Context, id string) (Listing, error) {
	var raw rentcastListing
	err := source.get(ctx, "/listings/sale/"+url.PathEscape(id), &raw)
	if errors.Is(err, errRentCastNotFound) {
		return Listing{}, ErrNotFound
	}
	if err != nil {
		return Listing{}, fmt.Errorf("rentcast sale listing: %w", err)
	}
	if raw.ID == "" {
		return Listing{}, ErrNotFound
	}
	return raw.toListing(nearestMarket(raw.Latitude, raw.Longitude)), nil
}

// RentEstimate returns RentCast's long-term rent estimate for the home, in
// whole dollars a month. For multi-family homes it is per unit.
func (source *RentCastSource) RentEstimate(ctx context.Context, listing Listing) (int, error) {
	query := url.Values{}
	query.Set("address", listing.Address)
	if listing.PropertyType != "" {
		query.Set("propertyType", listing.PropertyType)
	}
	if listing.Bedrooms > 0 {
		query.Set("bedrooms", strconv.Itoa(listing.Bedrooms))
	}
	if listing.Bathrooms > 0 {
		query.Set("bathrooms", strconv.FormatFloat(listing.Bathrooms, 'f', -1, 64))
	}
	if listing.SquareFeet > 0 {
		query.Set("squareFootage", strconv.Itoa(listing.SquareFeet))
	}
	var raw struct {
		Rent float64 `json:"rent"`
	}
	if err := source.get(ctx, "/avm/rent/long-term?"+query.Encode(), &raw); err != nil {
		return 0, fmt.Errorf("rentcast rent estimate: %w", err)
	}
	return int(raw.Rent + 0.5), nil
}

var errRentCastNotFound = errors.New("rentcast: not found")

func (source *RentCastSource) get(ctx context.Context, path string, target any) error {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, source.baseURL+path, nil)
	if err != nil {
		return err
	}
	request.Header.Set("X-Api-Key", source.apiKey)
	request.Header.Set("Accept", "application/json")
	response, err := source.httpClient.Do(request)
	if err != nil {
		return err
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode == http.StatusNotFound {
		return errRentCastNotFound
	}
	if response.StatusCode != http.StatusOK {
		return fmt.Errorf("unexpected status %d", response.StatusCode)
	}
	return json.NewDecoder(io.LimitReader(response.Body, maxRentCastBytes)).Decode(target)
}

func (item rentcastListing) toListing(market Code) Listing {
	listing := Listing{
		ID:            item.ID,
		Source:        SourceRentCast,
		Market:        market,
		Title:         firstNonEmpty(item.AddressLine1, item.FormattedAddress),
		Address:       item.FormattedAddress,
		City:          item.City,
		State:         item.State,
		ZipCode:       item.ZipCode,
		Latitude:      item.Latitude,
		Longitude:     item.Longitude,
		Price:         int(item.Price + 0.5),
		Bedrooms:      int(item.Bedrooms),
		Bathrooms:     item.Bathrooms,
		SquareFeet:    int(item.SquareFootage),
		LotSquareFeet: int(item.LotSize),
		PropertyType:  item.PropertyType,
		ListedAt:      parseRentCastTime(item.ListedDate),
		ListingURL:    zillowSearchURL(item.FormattedAddress),
		ListingSite:   "Zillow",
	}
	listing.OriginalPrice = originalPrice(item)
	switch {
	case item.ListingAgent != nil && item.ListingAgent.Name != "":
		listing.PostedBy.Name = item.ListingAgent.Name
		if item.ListingOffice != nil {
			listing.PostedBy.Meta = item.ListingOffice.Name
		}
	case item.ListingOffice != nil && item.ListingOffice.Name != "":
		listing.PostedBy.Name = item.ListingOffice.Name
	default:
		listing.PostedBy.Name = "Listing agent"
	}
	if listing.PostedBy.Meta == "" {
		listing.PostedBy.Meta = "Listing agent"
	}
	return listing
}

// originalPrice finds a higher asking price earlier in the same listing
// period - a price cut. 0 when there was none.
func originalPrice(item rentcastListing) int {
	highest := 0.0
	for _, entry := range item.History {
		if entry.Event != "" && entry.Event != "Sale Listing" {
			continue
		}
		if item.ListedDate != "" && entry.ListedDate != "" && entry.ListedDate != item.ListedDate {
			continue
		}
		if entry.Price > highest {
			highest = entry.Price
		}
	}
	if highest > item.Price {
		return int(highest + 0.5)
	}
	return 0
}

func parseRentCastTime(value string) time.Time {
	if value == "" {
		return time.Time{}
	}
	if parsed, err := time.Parse(time.RFC3339, value); err == nil {
		return parsed
	}
	if parsed, err := time.Parse("2006-01-02", value); err == nil {
		return parsed
	}
	return time.Time{}
}

// zillowSearchURL links to Zillow's page for an address. RentCast doesn't
// return the listing's own URL, and Zillow resolves an address search
// straight to the home's page when it knows it.
func zillowSearchURL(address string) string {
	if strings.TrimSpace(address) == "" {
		return ""
	}
	slug := strings.Join(strings.Fields(address), "-")
	// Commas are legal in a path and are how Zillow's own address URLs read.
	return "https://www.zillow.com/homes/" + strings.ReplaceAll(url.PathEscape(slug), "%2C", ",") + "_rb/"
}

// nearestMarket picks the market whose center is closest, for a listing
// fetched by id.
func nearestMarket(latitude, longitude float64) Code {
	var best Code
	bestDistance := -1.0
	for code, market := range Markets {
		dLat := market.Latitude - latitude
		dLon := market.Longitude - longitude
		distance := dLat*dLat + dLon*dLon
		if bestDistance < 0 || distance < bestDistance || (distance == bestDistance && code < best) {
			best, bestDistance = code, distance
		}
	}
	return best
}

func firstNonEmpty(values ...string) string {
	for _, value := range values {
		if strings.TrimSpace(value) != "" {
			return strings.TrimSpace(value)
		}
	}
	return ""
}
