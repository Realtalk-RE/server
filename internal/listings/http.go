package listings

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
	"github.com/google/uuid"
)

const maxRequestBytes = 16 << 10

type UseCases interface {
	Search(ctx context.Context, market Market, limit int) (SearchResult, error)
	Get(ctx context.Context, id string) (Listing, error)
	Create(ctx context.Context, actor uuid.UUID, input NewListing) (Listing, error)
	Delete(ctx context.Context, actor uuid.UUID, id string) error
	Lookup(ctx context.Context, query string) (PropertyDraft, error)
	PhotoKey(ctx context.Context, id string) (string, error)
}

type HTTPHandler struct {
	listings UseCases
	photos   PhotoReader
	now      func() time.Time
}

func NewHTTPHandler(listings UseCases) *HTTPHandler {
	return &HTTPHandler{listings: listings, now: time.Now}
}

func (handler *HTTPHandler) EnablePhotos(photos PhotoReader) {
	handler.photos = photos
}

type posterView struct {
	Name      string `json:"name"`
	Handle    string `json:"handle,omitempty"`
	AvatarURL string `json:"avatar_url"`
	Meta      string `json:"meta"`
}

type listingView struct {
	ID            string     `json:"id"`
	Source        Source     `json:"source"`
	Market        Code       `json:"market"`
	Title         string     `json:"title"`
	Address       string     `json:"address"`
	City          string     `json:"city"`
	State         string     `json:"state"`
	ZipCode       string     `json:"zip_code"`
	Latitude      float64    `json:"latitude"`
	Longitude     float64    `json:"longitude"`
	Price         int        `json:"price"`
	OriginalPrice int        `json:"original_price"`
	Bedrooms      int        `json:"bedrooms"`
	Bathrooms     float64    `json:"bathrooms"`
	SquareFeet    int        `json:"square_feet"`
	LotSquareFeet int        `json:"lot_square_feet"`
	PropertyType  string     `json:"property_type"`
	Units         int        `json:"units"`
	DaysListed    int        `json:"days_listed"`
	ListedAt      string     `json:"listed_at"`
	RentEstimate  int        `json:"rent_estimate"`
	ListingURL    string     `json:"listing_url"`
	ListingSite   string     `json:"listing_site"`
	ImageURL      string     `json:"image_url"`
	PostedBy      posterView `json:"posted_by"`
}

type propertyDraftView struct {
	Market       Code    `json:"market"`
	Title        string  `json:"title"`
	Address      string  `json:"address"`
	City         string  `json:"city"`
	State        string  `json:"state"`
	ZipCode      string  `json:"zip_code"`
	Latitude     float64 `json:"latitude"`
	Longitude    float64 `json:"longitude"`
	Price        int     `json:"price"`
	Bedrooms     int     `json:"bedrooms"`
	Bathrooms    float64 `json:"bathrooms"`
	SquareFeet   int     `json:"square_feet"`
	PropertyType string  `json:"property_type"`
	Units        int     `json:"units"`
	RentEstimate int     `json:"rent_estimate"`
	ListingURL   string  `json:"listing_url"`
	ListingSite  string  `json:"listing_site"`
}

type sourceView struct {
	Name string `json:"name"`
	URL  string `json:"url"`
	AsOf string `json:"as_of"`
}

type createListingRequest struct {
	Market        string  `json:"market"`
	Title         string  `json:"title"`
	Address       string  `json:"address"`
	City          string  `json:"city"`
	State         string  `json:"state"`
	ZipCode       string  `json:"zip_code"`
	Latitude      float64 `json:"latitude"`
	Longitude     float64 `json:"longitude"`
	Price         int     `json:"price"`
	OriginalPrice int     `json:"original_price"`
	Bedrooms      int     `json:"bedrooms"`
	Bathrooms     float64 `json:"bathrooms"`
	SquareFeet    int     `json:"square_feet"`
	PropertyType  string  `json:"property_type"`
	Units         int     `json:"units"`
	RentEstimate  int     `json:"rent_estimate"`
	ListingURL    string  `json:"listing_url"`
	ImageKey      string  `json:"image_key"`
}

func (handler *HTTPHandler) Lookup(w http.ResponseWriter, r *http.Request) {
	if _, ok := accounts.UserID(r.Context()); !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	draft, err := handler.listings.Lookup(r.Context(), r.URL.Query().Get("q"))
	if err != nil {
		writeListingError(w, "look up property", err)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	writeJSON(w, http.StatusOK, map[string]any{"property": propertyDraftView(draft)})
}

func (handler *HTTPHandler) Photo(w http.ResponseWriter, r *http.Request) {
	if handler.photos == nil {
		http.NotFound(w, r)
		return
	}
	key, err := handler.listings.PhotoKey(r.Context(), r.PathValue("id"))
	if errors.Is(err, ErrNotFound) {
		http.NotFound(w, r)
		return
	}
	if err != nil {
		writeListingError(w, "read listing photo", err)
		return
	}
	body, contentType, err := handler.photos.GetObject(r.Context(), key)
	if errors.Is(err, uploads.ErrImageNotFound) {
		http.NotFound(w, r)
		return
	}
	if err != nil {
		writeListingError(w, "read listing photo", err)
		return
	}
	defer func() { _ = body.Close() }()
	w.Header().Set("Content-Type", string(contentType))
	w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
	_, _ = io.Copy(w, body)
}

// List handles GET /api/v1/listings?market=PHX&limit=50. Public.
func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	code := r.URL.Query().Get("market")
	if code == "" {
		code = "PHX"
	}
	market, err := ParseCode(code)
	if err != nil {
		writeError(w, http.StatusNotFound, "unknown market")
		return
	}
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	box, inArea, err := ParseBoundingBox(r.URL.Query().Get("bbox"))
	if err != nil {
		writeError(w, http.StatusBadRequest, ErrInvalidBoundingBox.Error())
		return
	}
	if inArea {
		limit = MaxLimit
	}

	result, err := handler.listings.Search(r.Context(), market, limit)
	if err != nil {
		slog.Error("Search listings", "market", market.Code, "error", err)
		writeError(w, http.StatusInternalServerError, "could not load listings")
		return
	}
	if inArea {
		result.Listings = FilterByBox(result.Listings, box)
	}
	now := handler.now()
	views := make([]listingView, 0, len(result.Listings))
	for _, listing := range result.Listings {
		views = append(views, toListingView(listing, now))
	}
	sources := []sourceView{{Name: "RealTalk members", URL: "", AsOf: now.UTC().Format(time.RFC3339)}}
	if !result.ThirdPartyAsOf.IsZero() {
		sources = append(sources, sourceView{
			Name: "RentCast",
			URL:  "https://www.rentcast.io",
			AsOf: result.ThirdPartyAsOf.UTC().Format(time.RFC3339),
		})
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{
		"market":   market.Code,
		"name":     market.Name,
		"center":   map[string]float64{"latitude": market.Latitude, "longitude": market.Longitude},
		"listings": views,
		"sources":  sources,
	})
}

// Get handles GET /api/v1/listings/{id}. Public.
func (handler *HTTPHandler) Get(w http.ResponseWriter, r *http.Request) {
	listing, err := handler.listings.Get(r.Context(), r.PathValue("id"))
	if err != nil {
		writeListingError(w, "get listing", err)
		return
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{"listing": toListingView(listing, handler.now())})
}

// Create handles POST /api/v1/listings. Signed in, with a forum handle.
func (handler *HTTPHandler) Create(w http.ResponseWriter, r *http.Request) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	var request createListingRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	listing, err := handler.listings.Create(r.Context(), actor, NewListing{
		Market:        Code(request.Market),
		Title:         request.Title,
		Address:       request.Address,
		City:          request.City,
		State:         request.State,
		ZipCode:       request.ZipCode,
		Latitude:      request.Latitude,
		Longitude:     request.Longitude,
		Price:         request.Price,
		OriginalPrice: request.OriginalPrice,
		Bedrooms:      request.Bedrooms,
		Bathrooms:     request.Bathrooms,
		SquareFeet:    request.SquareFeet,
		PropertyType:  request.PropertyType,
		Units:         request.Units,
		RentEstimate:  request.RentEstimate,
		ListingURL:    request.ListingURL,
		ImageKey:      request.ImageKey,
	})
	if err != nil {
		writeListingError(w, "create listing", err)
		return
	}
	writeJSON(w, http.StatusCreated, map[string]any{"listing": toListingView(listing, handler.now())})
}

// Delete handles DELETE /api/v1/listings/{id}. Only the author may delete.
func (handler *HTTPHandler) Delete(w http.ResponseWriter, r *http.Request) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
		return
	}
	if err := handler.listings.Delete(r.Context(), actor, r.PathValue("id")); err != nil {
		writeListingError(w, "delete listing", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func toListingView(listing Listing, now time.Time) listingView {
	listedAt := ""
	if !listing.ListedAt.IsZero() {
		listedAt = listing.ListedAt.UTC().Format(time.RFC3339)
	}
	return listingView{
		ID:            listing.ID,
		Source:        listing.Source,
		Market:        listing.Market,
		Title:         listing.Title,
		Address:       listing.Address,
		City:          listing.City,
		State:         listing.State,
		ZipCode:       listing.ZipCode,
		Latitude:      listing.Latitude,
		Longitude:     listing.Longitude,
		Price:         listing.Price,
		OriginalPrice: listing.OriginalPrice,
		Bedrooms:      listing.Bedrooms,
		Bathrooms:     listing.Bathrooms,
		SquareFeet:    listing.SquareFeet,
		LotSquareFeet: listing.LotSquareFeet,
		PropertyType:  listing.PropertyType,
		Units:         listing.Units,
		DaysListed:    listing.DaysListed(now),
		ListedAt:      listedAt,
		RentEstimate:  listing.RentEstimate,
		ListingURL:    listing.ListingURL,
		ListingSite:   listing.ListingSite,
		ImageURL:      photoURL(listing),
		PostedBy: posterView{
			Name:      listing.PostedBy.Name,
			Handle:    listing.PostedBy.Handle,
			AvatarURL: listing.PostedBy.AvatarURL,
			Meta:      listing.PostedBy.Meta,
		},
	}
}

func photoURL(listing Listing) string {
	if listing.ImageKey == "" {
		return ""
	}
	return "/api/v1/listings/" + listing.ID + "/photo"
}

func writeListingError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalidListing):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "not found")
	case errors.Is(err, ErrProfileMissing):
		writeError(w, http.StatusConflict, err.Error())
	case errors.Is(err, ErrLookupUnavailable):
		writeError(w, http.StatusServiceUnavailable, err.Error())
	default:
		slog.Error("Listing request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func decodeJSON(w http.ResponseWriter, r *http.Request, target any) bool {
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxRequestBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON request")
		return false
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return false
	}
	return true
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
