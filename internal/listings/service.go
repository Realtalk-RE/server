package listings

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"net/url"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/google/uuid"
)

const (
	// saleTTL is how long one RentCast search answers every request for a
	// market. Each search is one request against a small monthly quota
	// (50 on the free plan), so a day is the floor, not a ceiling.
	saleTTL = 24 * time.Hour
	// rentTTL is how long one rent estimate is kept for a listing.
	rentTTL = 30 * 24 * time.Hour
	// retryAfter keeps a RentCast outage (or a used-up quota) from turning
	// into a request per visitor.
	retryAfter = 15 * time.Minute

	DefaultLimit = 50
	MaxLimit     = 100
	// rentcastPageSize is what one cached search asks RentCast for; requests
	// with a smaller limit are cut from it.
	rentcastPageSize = MaxLimit
)

// Service merges member listings with third-party ones.
type Service struct {
	sale    SaleSource // nil when RENTCAST_API_KEY is unset
	geocode Geocoder
	images  ImageFinder
	mirror  PhotoMirror
	photos  Photos
	members MemberStore
	now     func() time.Time
	newID   func() uuid.UUID

	mu      sync.Mutex
	sales   map[Code]saleEntry
	rents   map[string]rentEntry
	lookups map[string]lookupEntry
}

type lookupEntry struct {
	listing      Listing
	fetchedAt    time.Time
	rentFailedAt time.Time
}

type saleEntry struct {
	listings  []Listing
	fetchedAt time.Time
	failedAt  time.Time
}

type rentEntry struct {
	rent      int
	fetchedAt time.Time
	failed    bool
}

// NewService returns a service. sale may be nil.
func NewService(sale SaleSource, members MemberStore) *Service {
	service := &Service{
		members: members,
		now:     time.Now,
		newID:   uuid.New,
		sales:   map[Code]saleEntry{},
		rents:   map[string]rentEntry{},
		lookups: map[string]lookupEntry{},
	}
	// A typed nil (*RentCastSource)(nil) must not count as a source.
	if source, ok := sale.(*RentCastSource); !ok || source != nil {
		service.sale = sale
	}
	return service
}

// SearchResult is one page of listings plus when the third-party part was
// fetched (zero when it wasn't used).
type SearchResult struct {
	Market         Market
	Listings       []Listing
	ThirdPartyAsOf time.Time
}

// ClampLimit keeps a requested page size within 1..MaxLimit.
func ClampLimit(limit int) int {
	switch {
	case limit <= 0:
		return DefaultLimit
	case limit > MaxLimit:
		return MaxLimit
	default:
		return limit
	}
}

// Search returns market's listings: member posts first (newest first), then
// third-party listings (newest listed first), with a third-party listing
// dropped when a member already posted the same address.
func (service *Service) Search(ctx context.Context, market Market, limit int) (SearchResult, error) {
	limit = ClampLimit(limit)
	members, err := service.members.ListByMarket(ctx, market.Code, limit)
	if err != nil {
		return SearchResult{}, fmt.Errorf("member listings: %w", err)
	}
	sale, asOf := service.saleListings(ctx, market)

	posted := map[string]bool{}
	for _, listing := range members {
		posted[normalizeAddress(listing.Address)] = true
	}
	merged := append([]Listing{}, members...)
	for _, listing := range sale {
		if len(merged) >= limit {
			break
		}
		if posted[normalizeAddress(listing.Address)] {
			continue
		}
		merged = append(merged, service.withCachedRent(listing))
	}
	if len(merged) > limit {
		merged = merged[:limit]
	}
	return SearchResult{Market: market, Listings: merged, ThirdPartyAsOf: asOf}, nil
}

// Get returns one listing. A third-party listing also gets its rent
// estimate, fetched once and kept for rentTTL.
func (service *Service) Get(ctx context.Context, id string) (Listing, error) {
	id = strings.TrimSpace(id)
	if id == "" {
		return Listing{}, ErrNotFound
	}
	if memberID, err := uuid.Parse(id); err == nil {
		return service.members.Get(ctx, memberID)
	}
	if service.sale == nil {
		return Listing{}, ErrNotFound
	}
	listing, ok := service.cachedSale(id)
	if !ok {
		fetched, err := service.sale.SaleListing(ctx, id)
		if err != nil {
			return Listing{}, err
		}
		listing = fetched
	}
	return service.withRent(ctx, listing), nil
}

func (service *Service) Create(ctx context.Context, actor uuid.UUID, input NewListing) (Listing, error) {
	clean, err := validate(input)
	if err != nil {
		return Listing{}, err
	}
	record := ListingRecord{ID: service.newID(), AuthorID: actor, NewListing: clean, CreatedAt: service.now()}
	if err := service.members.Create(ctx, record); err != nil {
		return Listing{}, err
	}
	return service.members.Get(ctx, record.ID)
}

// Delete removes a member's own listing.
func (service *Service) Delete(ctx context.Context, actor uuid.UUID, id string) error {
	listingID, err := uuid.Parse(strings.TrimSpace(id))
	if err != nil {
		return ErrNotFound
	}
	return service.members.Delete(ctx, actor, listingID)
}

func (service *Service) WithImageFinder(images ImageFinder) *Service {
	service.images = images
	return service
}

func (service *Service) WithPhotoMirror(mirror PhotoMirror) *Service {
	service.mirror = mirror
	return service
}

func (service *Service) WithPhotos(photos Photos) *Service {
	service.photos = photos
	return service
}

func (service *Service) WithGeocoder(geocoder Geocoder) *Service {
	service.geocode = geocoder
	return service
}

func (service *Service) Lookup(ctx context.Context, query string) (PropertyDraft, error) {
	query = strings.TrimSpace(query)
	if query == "" || len(query) > lookupQueryMaxBytes {
		return PropertyDraft{}, invalid("paste a listing link or type an address")
	}
	address, listingURL, err := addressFromQuery(query)
	if err != nil {
		return PropertyDraft{}, err
	}
	found, err := service.locate(ctx, address)
	if err != nil {
		return PropertyDraft{}, err
	}
	market, ok := marketNear(found.Latitude, found.Longitude)
	if !ok {
		return PropertyDraft{}, invalid("RealTalk covers " + coveredMarketNames() + " so far")
	}
	if listingURL == "" {
		listingURL = found.ListingURL
	}
	return PropertyDraft{
		ImageURL:     service.listingImage(ctx, listingURL, found),
		Market:       market,
		Title:        firstNonEmpty(found.Title, found.Address),
		Address:      found.Address,
		City:         found.City,
		State:        strings.ToUpper(found.State),
		ZipCode:      found.ZipCode,
		Latitude:     found.Latitude,
		Longitude:    found.Longitude,
		Price:        found.Price,
		Bedrooms:     found.Bedrooms,
		Bathrooms:    found.Bathrooms,
		SquareFeet:   found.SquareFeet,
		PropertyType: memberPropertyType(found.PropertyType),
		Units:        found.Units,
		RentEstimate: found.RentEstimate,
		ListingURL:   listingURL,
		ListingSite:  SiteName(listingURL),
	}, nil
}

func (service *Service) listingImage(ctx context.Context, listingURL string, found Listing) string {
	return service.compressedPhoto(ctx, service.sourcePhoto(ctx, listingURL, found))
}

func (service *Service) sourcePhoto(ctx context.Context, listingURL string, found Listing) string {
	if image := service.mlsPhoto(ctx, found); image != "" {
		return image
	}
	if service.images == nil || listingURL == "" {
		return ""
	}
	image, err := service.images.FindImage(ctx, listingURL)
	if err != nil {
		slog.Info("Listing photo not found", "site", SiteName(listingURL), "error", err)
		return ""
	}
	return image
}

func (service *Service) compressedPhoto(ctx context.Context, source string) string {
	if source == "" || service.mirror == nil {
		return source
	}
	stored, err := service.mirror.MirrorListingPhoto(ctx, source)
	if err != nil {
		slog.Warn("Listing photo kept uncompressed", "error", err)
		return source
	}
	return stored
}

func (service *Service) mlsPhoto(ctx context.Context, found Listing) string {
	if service.photos == nil || found.Title == "" {
		return ""
	}
	image, err := service.photos.FindPhoto(ctx, found.Title, found.ZipCode)
	if err != nil {
		slog.Info("MLS photo not found", "error", err)
		return ""
	}
	return image
}

func (service *Service) locate(ctx context.Context, address string) (Listing, error) {
	var saleErr error = ErrLookupUnavailable
	if service.sale != nil {
		found, err := service.lookupAddress(ctx, address)
		if err == nil {
			return found, nil
		}
		saleErr = err
		if !errors.Is(err, ErrNotFound) {
			slog.Error("Address lookup fell back to geocoder", "error", err)
		}
	}
	if service.geocode == nil {
		if errors.Is(saleErr, ErrNotFound) {
			return Listing{}, invalid("we couldn't find that address, check it and try again")
		}
		return Listing{}, saleErr
	}
	place, err := service.geocode.Geocode(ctx, address)
	if errors.Is(err, ErrNotFound) {
		return Listing{}, invalid("we couldn't find that address, check it and try again")
	}
	if err != nil {
		slog.Error("Geocoder failed", "error", err)
		return Listing{}, ErrLookupUnavailable
	}
	return Listing{
		Title: place.Title, Address: place.Address, City: place.City, State: place.State,
		ZipCode: place.ZipCode, Latitude: place.Latitude, Longitude: place.Longitude,
	}, nil
}

func (service *Service) lookupAddress(ctx context.Context, address string) (Listing, error) {
	cacheKey := normalizeAddress(address)
	cached, ok := service.cachedLookup(cacheKey)
	switch {
	case !ok:
		fetched, err := service.fetchLookup(ctx, address)
		if err != nil {
			return Listing{}, err
		}
		return service.storeLookup(cacheKey, fetched).listing, nil
	case cached.rentRetryDue(service.now()):
		return service.storeLookup(cacheKey, service.estimateLookupRent(ctx, cached)).listing, nil
	default:
		return cached.listing, nil
	}
}

func (service *Service) fetchLookup(ctx context.Context, address string) (lookupEntry, error) {
	found, err := service.sale.LookupAddress(ctx, address)
	if err != nil {
		return lookupEntry{}, err
	}
	entry := lookupEntry{listing: found, fetchedAt: service.now()}
	if found.RentEstimate != 0 {
		return entry, nil
	}
	return service.estimateLookupRent(ctx, entry), nil
}

func (entry lookupEntry) rentRetryDue(now time.Time) bool {
	return !entry.rentFailedAt.IsZero() && now.Sub(entry.rentFailedAt) >= retryAfter
}

func (service *Service) estimateLookupRent(ctx context.Context, entry lookupEntry) lookupEntry {
	rent, err := service.sale.RentEstimate(ctx, entry.listing)
	if err != nil {
		slog.Error("Rent estimate for lookup", "error", err)
		entry.rentFailedAt = service.now()
		return entry
	}
	entry.listing.RentEstimate = rent
	entry.rentFailedAt = time.Time{}
	return entry
}

func (service *Service) cachedLookup(cacheKey string) (lookupEntry, bool) {
	service.mu.Lock()
	defer service.mu.Unlock()
	entry, ok := service.lookups[cacheKey]
	return entry, ok && service.now().Sub(entry.fetchedAt) < rentTTL
}

func (service *Service) storeLookup(cacheKey string, entry lookupEntry) lookupEntry {
	service.mu.Lock()
	defer service.mu.Unlock()
	cached, ok := service.lookups[cacheKey]
	failedAfterAnotherSucceeded := ok && !entry.rentFailedAt.IsZero() && cached.rentFailedAt.IsZero() &&
		service.now().Sub(cached.fetchedAt) < rentTTL
	if failedAfterAnotherSucceeded {
		return cached
	}
	service.lookups[cacheKey] = entry
	return entry
}

func addressFromQuery(query string) (address string, listingURL string, err error) {
	lower := strings.ToLower(query)
	if strings.HasPrefix(lower, "http://") {
		query = "https://" + query[len("http://"):]
		lower = strings.ToLower(query)
	}
	if !strings.HasPrefix(lower, "https://") {
		return query, "", nil
	}
	if err := checkListingURL(query); err != nil {
		return "", "", err
	}
	parsed, _ := url.Parse(query)
	address = addressFromListingPath(SiteName(query), parsed.Path)
	if address == "" {
		return "", "", invalid("we couldn't read an address from that link, type the address instead")
	}
	return address, query, nil
}

func addressFromListingPath(site, path string) string {
	segments := strings.FieldsFunc(path, func(r rune) bool { return r == '/' })
	switch site {
	case "Zillow":
		return zillowAddress(segments)
	case "Redfin":
		return redfinAddress(segments)
	case "Realtor.com":
		return realtorAddress(segments)
	}
	return ""
}

func zillowAddress(segments []string) string {
	slug := segmentAfter(segments, "homedetails")
	words := strings.Split(slug, "-")
	count := len(words)
	if count < 4 || !isZipCode(words[count-1]) || len(words[count-2]) != 2 {
		return ""
	}
	return strings.Join(words[:count-2], " ") + ", " + strings.ToUpper(words[count-2]) + " " + words[count-1]
}

func redfinAddress(segments []string) string {
	if len(segments) < 4 || len(segments[0]) != 2 {
		return ""
	}
	state, city, slug := strings.ToUpper(segments[0]), strings.ReplaceAll(segments[1], "-", " "), segments[2]
	words := strings.Split(slug, "-")
	count := len(words)
	if count < 2 || !isZipCode(words[count-1]) {
		return ""
	}
	street := strings.Join(words[:count-1], " ")
	if unit, found := strings.CutPrefix(segments[3], "unit-"); found {
		street += " Unit " + strings.ToUpper(unit)
	}
	return street + ", " + city + ", " + state + " " + words[count-1]
}

func realtorAddress(segments []string) string {
	parts := strings.Split(segmentAfter(segments, "realestateandhomes-detail"), "_")
	if len(parts) < 4 || len(parts[2]) != 2 || !isZipCode(parts[3]) {
		return ""
	}
	street := strings.ReplaceAll(parts[0], "-", " ")
	city := strings.ReplaceAll(parts[1], "-", " ")
	return street + ", " + city + ", " + strings.ToUpper(parts[2]) + " " + parts[3]
}

func segmentAfter(segments []string, marker string) string {
	for i, segment := range segments {
		if segment == marker && i+1 < len(segments) {
			return segments[i+1]
		}
	}
	return ""
}

func isZipCode(value string) bool {
	if len(value) != 5 {
		return false
	}
	for _, r := range value {
		if r < '0' || r > '9' {
			return false
		}
	}
	return true
}

func memberPropertyType(rentcastType string) string {
	if PropertyTypes[rentcastType] {
		return rentcastType
	}
	if rentcastType == "Apartment" {
		return "Multi-Family"
	}
	return ""
}

func marketNear(latitude, longitude float64) (Code, bool) {
	if latitude == 0 && longitude == 0 {
		return "", false
	}
	code := nearestMarket(latitude, longitude)
	market := Markets[code]
	return code, milesBetween(latitude, longitude, market.Latitude, market.Longitude) <= MarketReachMiles
}

func milesBetween(latitudeA, longitudeA, latitudeB, longitudeB float64) float64 {
	const earthRadiusMiles = 3958.8
	toRadians := func(degrees float64) float64 { return degrees * math.Pi / 180 }
	dLat := toRadians(latitudeB - latitudeA)
	dLon := toRadians(longitudeB - longitudeA)
	h := math.Sin(dLat/2)*math.Sin(dLat/2) +
		math.Cos(toRadians(latitudeA))*math.Cos(toRadians(latitudeB))*math.Sin(dLon/2)*math.Sin(dLon/2)
	return 2 * earthRadiusMiles * math.Asin(math.Sqrt(h))
}

func coveredMarketNames() string {
	codes := make([]string, 0, len(Markets))
	for code := range Markets {
		codes = append(codes, string(code))
	}
	sort.Strings(codes)
	names := make([]string, 0, len(codes))
	for _, code := range codes {
		names = append(names, Markets[Code(code)].Name)
	}
	return strings.Join(names[:len(names)-1], ", ") + " and " + names[len(names)-1]
}

// saleListings returns market's cached third-party listings, refreshing
// them when stale. A failed refresh is logged and the last good copy (if
// any) keeps being served.
func (service *Service) saleListings(ctx context.Context, market Market) ([]Listing, time.Time) {
	if service.sale == nil {
		return nil, time.Time{}
	}
	service.mu.Lock()
	defer service.mu.Unlock()

	now := service.now()
	entry := service.sales[market.Code]
	fresh := !entry.fetchedAt.IsZero() && now.Sub(entry.fetchedAt) < saleTTL
	backingOff := !entry.failedAt.IsZero() && now.Sub(entry.failedAt) < retryAfter
	if fresh || backingOff {
		return entry.listings, entry.fetchedAt
	}

	listings, err := service.sale.SaleListings(ctx, market, rentcastPageSize)
	if err != nil {
		entry.failedAt = now
		service.sales[market.Code] = entry
		slog.Error("Third-party listings", "market", market.Code, "error", err)
		return entry.listings, entry.fetchedAt
	}
	sort.SliceStable(listings, func(i, j int) bool { return listings[i].ListedAt.After(listings[j].ListedAt) })
	service.sales[market.Code] = saleEntry{listings: listings, fetchedAt: now}
	return listings, now
}

func (service *Service) cachedSale(id string) (Listing, bool) {
	service.mu.Lock()
	defer service.mu.Unlock()
	for _, entry := range service.sales {
		for _, listing := range entry.listings {
			if listing.ID == id {
				return listing, true
			}
		}
	}
	return Listing{}, false
}

func (service *Service) withCachedRent(listing Listing) Listing {
	service.mu.Lock()
	defer service.mu.Unlock()
	if entry, ok := service.rents[listing.ID]; ok && !entry.failed && service.now().Sub(entry.fetchedAt) < rentTTL {
		listing.RentEstimate = entry.rent
	}
	return listing
}

// withRent fills a third-party listing's rent estimate. The lock is not
// held across the network call; two first visitors at once may both fetch,
// which costs one extra request and nothing else.
func (service *Service) withRent(ctx context.Context, listing Listing) Listing {
	if listing.Source != SourceRentCast || listing.RentEstimate > 0 || listing.Address == "" {
		return listing
	}
	service.mu.Lock()
	entry, ok := service.rents[listing.ID]
	now := service.now()
	service.mu.Unlock()
	if ok {
		if entry.failed && now.Sub(entry.fetchedAt) < retryAfter {
			return listing
		}
		if !entry.failed && now.Sub(entry.fetchedAt) < rentTTL {
			listing.RentEstimate = entry.rent
			return listing
		}
	}

	rent, err := service.sale.RentEstimate(ctx, listing)
	service.mu.Lock()
	defer service.mu.Unlock()
	if err != nil {
		slog.Error("Rent estimate", "listing", listing.ID, "error", err)
		service.rents[listing.ID] = rentEntry{fetchedAt: now, failed: true}
		return listing
	}
	service.rents[listing.ID] = rentEntry{rent: rent, fetchedAt: now}
	listing.RentEstimate = rent
	return listing
}

// validate trims and checks a member's listing.
func validate(input NewListing) (NewListing, error) {
	market, err := ParseCode(string(input.Market))
	if err != nil {
		return NewListing{}, invalid("market must be one of the markets the map covers")
	}
	input.Market = market.Code
	input.Title = strings.TrimSpace(input.Title)
	input.Address = strings.TrimSpace(input.Address)
	input.City = strings.TrimSpace(input.City)
	input.State = strings.ToUpper(strings.TrimSpace(input.State))
	input.ZipCode = strings.TrimSpace(input.ZipCode)
	input.PropertyType = strings.TrimSpace(input.PropertyType)
	input.ListingURL = strings.TrimSpace(input.ListingURL)
	input.ImageURL = strings.TrimSpace(input.ImageURL)

	switch {
	case input.Title == "" || len([]rune(input.Title)) > 120:
		return NewListing{}, invalid("title must be 1-120 characters")
	case input.Address == "" || len(input.Address) > 200:
		return NewListing{}, invalid("address must be 1-200 characters")
	case input.City == "" || len(input.City) > 80:
		return NewListing{}, invalid("city must be 1-80 characters")
	case len(input.State) != 2:
		return NewListing{}, invalid("state must be a 2-letter code")
	case len(input.ZipCode) > 10:
		return NewListing{}, invalid("zip code must be at most 10 characters")
	case input.Latitude < -90 || input.Latitude > 90 || input.Longitude < -180 || input.Longitude > 180 ||
		(input.Latitude == 0 && input.Longitude == 0):
		return NewListing{}, invalid("latitude and longitude must be a real place")
	case input.Price <= 0 || input.Price > 100_000_000:
		return NewListing{}, invalid("price must be between $1 and $100,000,000")
	case input.OriginalPrice != 0 && (input.OriginalPrice <= input.Price || input.OriginalPrice > 100_000_000):
		return NewListing{}, invalid("original price must be higher than the price, or 0")
	case input.Bedrooms < 0 || input.Bedrooms > 100:
		return NewListing{}, invalid("bedrooms must be 0-100")
	case input.Bathrooms < 0 || input.Bathrooms > 100:
		return NewListing{}, invalid("bathrooms must be 0-100")
	case input.SquareFeet < 0 || input.SquareFeet > 1_000_000:
		return NewListing{}, invalid("square feet must be 0-1,000,000")
	case !PropertyTypes[input.PropertyType]:
		return NewListing{}, invalid("property type must be Single Family, Condo, Townhouse, Manufactured, Multi-Family or Land")
	case input.Units < 0 || input.Units > 1000:
		return NewListing{}, invalid("units must be 0-1000")
	case input.RentEstimate < 0 || input.RentEstimate > 1_000_000:
		return NewListing{}, invalid("rent estimate must be 0-1,000,000")
	}
	if input.ListingURL != "" {
		if err := checkListingURL(input.ListingURL); err != nil {
			return NewListing{}, err
		}
	}
	if err := checkImageURL(input.ImageURL); err != nil {
		return NewListing{}, err
	}
	return input, nil
}

// checkListingURL requires a plain https link to the page the home is
// listed on (Zillow, Redfin, ... - any site, since homes are listed
// everywhere).
func checkListingURL(raw string) error {
	if raw == "" || len(raw) > 2048 {
		return invalid("listing link must be 1-2048 characters")
	}
	parsed, err := url.Parse(raw)
	if err != nil || parsed.Scheme != "https" || parsed.Hostname() == "" || parsed.User != nil ||
		!strings.Contains(parsed.Hostname(), ".") {
		return invalid("listing link must be an https link to the page the home is listed on")
	}
	return nil
}

// SiteName names the site a listing link points at.
func SiteName(rawURL string) string {
	parsed, err := url.Parse(rawURL)
	if err != nil {
		return ""
	}
	host := strings.TrimPrefix(strings.ToLower(parsed.Hostname()), "www.")
	known := map[string]string{
		"zillow.com":  "Zillow",
		"redfin.com":  "Redfin",
		"realtor.com": "Realtor.com",
		"trulia.com":  "Trulia",
		"homes.com":   "Homes.com",
	}
	for domain, name := range known {
		if host == domain || strings.HasSuffix(host, "."+domain) {
			return name
		}
	}
	return host
}

func normalizeAddress(address string) string {
	return strings.Join(strings.Fields(strings.ToLower(strings.NewReplacer(",", " ", ".", " ", "#", " ").Replace(address))), " ")
}
