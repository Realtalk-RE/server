package listings

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
)

type fakeSale struct {
	listings     []Listing
	byID         map[string]Listing
	rent         int
	err          error
	rentErr      error
	searchCalls  int
	getCalls     int
	rentCalls    int
	lastPageSize int
	byAddress    map[string]Listing
	lookupCalls  int
	lastLookup   string
}

func (sale *fakeSale) SaleListings(ctx context.Context, market Market, limit int) ([]Listing, error) {
	sale.searchCalls++
	sale.lastPageSize = limit
	if sale.err != nil {
		return nil, sale.err
	}
	return append([]Listing{}, sale.listings...), nil
}

func (sale *fakeSale) SaleListing(ctx context.Context, id string) (Listing, error) {
	sale.getCalls++
	listing, ok := sale.byID[id]
	if !ok {
		return Listing{}, ErrNotFound
	}
	return listing, nil
}

func (sale *fakeSale) RentEstimate(ctx context.Context, listing Listing) (int, error) {
	sale.rentCalls++
	return sale.rent, sale.rentErr
}

func (sale *fakeSale) LookupAddress(ctx context.Context, address string) (Listing, error) {
	sale.lookupCalls++
	sale.lastLookup = address
	if sale.err != nil {
		return Listing{}, sale.err
	}
	listing, ok := sale.byAddress[address]
	if !ok {
		return Listing{}, ErrNotFound
	}
	return listing, nil
}

type fakeStore struct {
	listings []Listing
	created  []ListingRecord
	err      error
	deleted  []uuid.UUID
}

func (store *fakeStore) ListByMarket(ctx context.Context, market Code, limit int) ([]Listing, error) {
	if store.err != nil {
		return nil, store.err
	}
	var result []Listing
	for _, listing := range store.listings {
		if listing.Market == market {
			result = append(result, listing)
		}
	}
	return result, nil
}

func (store *fakeStore) Get(ctx context.Context, id uuid.UUID) (Listing, error) {
	for _, listing := range store.listings {
		if listing.ID == id.String() {
			return listing, nil
		}
	}
	return Listing{}, ErrNotFound
}

func (store *fakeStore) Create(ctx context.Context, record ListingRecord) error {
	store.created = append(store.created, record)
	store.listings = append(store.listings, Listing{ID: record.ID.String(), Source: SourceMember, Market: record.Market, Title: record.Title, ImageURL: record.ImageURL})
	return nil
}

func (store *fakeStore) Delete(ctx context.Context, actor, id uuid.UUID) error {
	store.deleted = append(store.deleted, id)
	return nil
}

var phoenix = Markets["PHX"]

func saleFixture(id, address string, listed time.Time) Listing {
	return Listing{ID: id, Source: SourceRentCast, Market: "PHX", Address: address, Price: 400000, ListedAt: listed}
}

func TestSearchPutsMembersFirstAndDropsDuplicateAddresses(t *testing.T) {
	day := time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC)
	member := Listing{ID: uuid.NewString(), Source: SourceMember, Market: "PHX", Address: "12 Main St, Mesa, AZ 85201"}
	sale := &fakeSale{listings: []Listing{
		saleFixture("old", "1 Old Rd, Mesa, AZ 85201", day),
		saleFixture("dup", "12 MAIN ST,  Mesa, AZ 85201", day.AddDate(0, 0, 5)),
		saleFixture("new", "9 New Ave, Mesa, AZ 85201", day.AddDate(0, 0, 9)),
	}}
	service := NewService(sale, &fakeStore{listings: []Listing{member}})

	result, err := service.Search(context.Background(), phoenix, 10)
	if err != nil {
		t.Fatal(err)
	}
	var ids []string
	for _, listing := range result.Listings {
		ids = append(ids, listing.ID)
	}
	want := []string{member.ID, "new", "old"}
	if strings.Join(ids, ",") != strings.Join(want, ",") {
		t.Fatalf("ids = %v, want %v", ids, want)
	}
	if result.ThirdPartyAsOf.IsZero() {
		t.Fatal("ThirdPartyAsOf should be set when RentCast was used")
	}
}

func TestSearchCachesRentCastPerMarket(t *testing.T) {
	sale := &fakeSale{listings: []Listing{saleFixture("a", "1 A St", time.Now())}}
	service := NewService(sale, &fakeStore{})
	now := time.Date(2026, 11, 15, 12, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }

	for i := 0; i < 3; i++ {
		if _, err := service.Search(context.Background(), phoenix, 5); err != nil {
			t.Fatal(err)
		}
	}
	if sale.searchCalls != 1 {
		t.Fatalf("searchCalls = %d, want 1 (cached)", sale.searchCalls)
	}
	if sale.lastPageSize != rentcastPageSize {
		t.Fatalf("page size = %d, want %d", sale.lastPageSize, rentcastPageSize)
	}
	now = now.Add(saleTTL + time.Minute)
	if _, err := service.Search(context.Background(), phoenix, 5); err != nil {
		t.Fatal(err)
	}
	if sale.searchCalls != 2 {
		t.Fatalf("searchCalls = %d, want 2 after TTL", sale.searchCalls)
	}
}

func TestSearchKeepsServingMembersWhenRentCastFails(t *testing.T) {
	member := Listing{ID: uuid.NewString(), Source: SourceMember, Market: "PHX"}
	sale := &fakeSale{err: errors.New("quota used up")}
	service := NewService(sale, &fakeStore{listings: []Listing{member}})

	for i := 0; i < 2; i++ {
		result, err := service.Search(context.Background(), phoenix, 5)
		if err != nil {
			t.Fatal(err)
		}
		if len(result.Listings) != 1 {
			t.Fatalf("listings = %d, want the member's one", len(result.Listings))
		}
	}
	if sale.searchCalls != 1 {
		t.Fatalf("searchCalls = %d, want 1 (backing off)", sale.searchCalls)
	}
}

func TestSearchWithoutRentCastKey(t *testing.T) {
	service := NewService(NewRentCastSource(Config{}), &fakeStore{})
	result, err := service.Search(context.Background(), phoenix, 5)
	if err != nil {
		t.Fatal(err)
	}
	if len(result.Listings) != 0 || !result.ThirdPartyAsOf.IsZero() {
		t.Fatalf("result = %+v, want empty with no third-party source", result)
	}
}

func TestSearchFailsWhenMemberStoreFails(t *testing.T) {
	service := NewService(nil, &fakeStore{err: errors.New("db down")})
	if _, err := service.Search(context.Background(), phoenix, 5); err == nil {
		t.Fatal("want an error")
	}
}

func TestGetFillsAndCachesRentEstimate(t *testing.T) {
	listing := saleFixture("rc-1", "1 A St, Mesa, AZ", time.Now())
	sale := &fakeSale{listings: []Listing{listing}, rent: 2450}
	service := NewService(sale, &fakeStore{})
	if _, err := service.Search(context.Background(), phoenix, 5); err != nil {
		t.Fatal(err)
	}

	for i := 0; i < 2; i++ {
		got, err := service.Get(context.Background(), "rc-1")
		if err != nil {
			t.Fatal(err)
		}
		if got.RentEstimate != 2450 {
			t.Fatalf("rent = %d, want 2450", got.RentEstimate)
		}
	}
	if sale.rentCalls != 1 || sale.getCalls != 0 {
		t.Fatalf("rentCalls = %d getCalls = %d, want 1 and 0 (found in search cache)", sale.rentCalls, sale.getCalls)
	}

	result, _ := service.Search(context.Background(), phoenix, 5)
	if result.Listings[0].RentEstimate != 2450 {
		t.Fatal("search should show a cached rent estimate")
	}
}

func TestGetFetchesUncachedListingByID(t *testing.T) {
	sale := &fakeSale{byID: map[string]Listing{"rc-9": saleFixture("rc-9", "9 B St", time.Now())}, rentErr: errors.New("no comps")}
	service := NewService(sale, &fakeStore{})
	got, err := service.Get(context.Background(), "rc-9")
	if err != nil {
		t.Fatal(err)
	}
	if got.ID != "rc-9" || got.RentEstimate != 0 {
		t.Fatalf("got %+v", got)
	}
	if _, err := service.Get(context.Background(), "missing"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
}

func validListing() NewListing {
	return NewListing{
		Market:       "phx",
		Title:        "  3/2 ranch in Mesa ",
		Address:      "12 Main St, Mesa, AZ 85201",
		City:         "Mesa",
		State:        "az",
		ZipCode:      "85201",
		Latitude:     33.41,
		Longitude:    -111.83,
		Price:        412500,
		Bedrooms:     3,
		Bathrooms:    2,
		PropertyType: "Single Family",
		ListingURL:   "https://www.redfin.com/AZ/Mesa/12-Main-St-85201/home/1",
	}
}

func TestCreateNormalizesAndStores(t *testing.T) {
	store := &fakeStore{}
	service := NewService(nil, store)
	actor := uuid.New()

	if _, err := service.Create(context.Background(), actor, validListing()); err != nil {
		t.Fatal(err)
	}
	record := store.created[0]
	if record.AuthorID != actor || record.Market != "PHX" || record.State != "AZ" || record.Title != "3/2 ranch in Mesa" {
		t.Fatalf("record = %+v", record)
	}
}

func TestCreateRejectsBadInput(t *testing.T) {
	cases := map[string]func(*NewListing){
		"unknown market":      func(l *NewListing) { l.Market = "NYC" },
		"empty title":         func(l *NewListing) { l.Title = " " },
		"no price":            func(l *NewListing) { l.Price = 0 },
		"cut not higher":      func(l *NewListing) { l.OriginalPrice = l.Price },
		"null island":         func(l *NewListing) { l.Latitude, l.Longitude = 0, 0 },
		"bad type":            func(l *NewListing) { l.PropertyType = "Castle" },
		"http link":           func(l *NewListing) { l.ListingURL = "http://zillow.com/x" },
		"javascript link":     func(l *NewListing) { l.ListingURL = "javascript:alert(1)" },
		"credentials in link": func(l *NewListing) { l.ListingURL = "https://user:pw@zillow.com/x" },
		"state too long":      func(l *NewListing) { l.State = "Arizona" },
	}
	for name, mutate := range cases {
		t.Run(name, func(t *testing.T) {
			input := validListing()
			mutate(&input)
			_, err := NewService(nil, &fakeStore{}).Create(context.Background(), uuid.New(), input)
			if !errors.Is(err, ErrInvalidListing) {
				t.Fatalf("err = %v, want ErrInvalidListing", err)
			}
		})
	}
}

func TestDeleteRejectsNonUUID(t *testing.T) {
	store := &fakeStore{}
	service := NewService(nil, store)
	if err := service.Delete(context.Background(), uuid.New(), "rc-1"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v, want ErrNotFound", err)
	}
	id := uuid.New()
	if err := service.Delete(context.Background(), uuid.New(), id.String()); err != nil || store.deleted[0] != id {
		t.Fatalf("err = %v deleted = %v", err, store.deleted)
	}
}

func TestSiteName(t *testing.T) {
	cases := map[string]string{
		"https://www.zillow.com/homedetails/x":  "Zillow",
		"https://redfin.com/AZ/x":               "Redfin",
		"https://www.realtor.com/x":             "Realtor.com",
		"https://listings.example-broker.com/1": "listings.example-broker.com",
	}
	for raw, want := range cases {
		if got := SiteName(raw); got != want {
			t.Errorf("SiteName(%q) = %q, want %q", raw, got, want)
		}
	}
}

func TestDaysListed(t *testing.T) {
	now := time.Date(2026, 11, 15, 0, 0, 0, 0, time.UTC)
	listing := Listing{ListedAt: now.AddDate(0, 0, -14)}
	if got := listing.DaysListed(now); got != 14 {
		t.Fatalf("DaysListed = %d, want 14", got)
	}
	if got := (Listing{}).DaysListed(now); got != 0 {
		t.Fatalf("unknown ListedAt = %d, want 0", got)
	}
}

func TestAddressFromListingLinks(t *testing.T) {
	cases := map[string]string{
		"https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/":                 "1234 E Main St Mesa, AZ 85201",
		"https://www.redfin.com/AZ/Mesa/1234-E-Main-St-85201/home/987":                                "1234 E Main St, Mesa, AZ 85201",
		"https://www.redfin.com/TX/Austin/500-Congress-Ave-78701/unit-4b/home/1":                      "500 Congress Ave Unit 4B, Austin, TX 78701",
		"https://www.realtor.com/realestateandhomes-detail/1234-E-Main-St_Mesa_AZ_85201_M12345-67890": "1234 E Main St, Mesa, AZ 85201",
		"http://zillow.com/homedetails/9-Elm-Ct-Las-Vegas-NV-89101/1_zpid/":                           "9 Elm Ct Las Vegas, NV 89101",
	}
	for link, want := range cases {
		address, listingURL, err := addressFromQuery(link)
		if err != nil || address != want || !strings.HasPrefix(listingURL, "https://") {
			t.Errorf("addressFromQuery(%q) = %q, %q, %v; want %q", link, address, listingURL, err, want)
		}
	}
}

func TestAddressFromQueryKeepsTypedAddress(t *testing.T) {
	address, listingURL, err := addressFromQuery("12 Main St, Mesa, AZ 85201")
	if err != nil || address != "12 Main St, Mesa, AZ 85201" || listingURL != "" {
		t.Fatalf("got %q %q %v", address, listingURL, err)
	}
}

func TestAddressFromUnreadableLinkAsksForTheAddress(t *testing.T) {
	for _, link := range []string{"https://www.zillow.com/b/some-building/", "https://broker.example.com/listing/42"} {
		if _, _, err := addressFromQuery(link); !errors.Is(err, ErrInvalidListing) {
			t.Errorf("addressFromQuery(%q) err = %v, want ErrInvalidListing", link, err)
		}
	}
}

func mesaLookupFixture() Listing {
	return Listing{
		Source: SourceRentCast, Title: "1234 E Main St", Address: "1234 E Main St, Mesa, AZ 85201",
		City: "Mesa", State: "AZ", ZipCode: "85201", Latitude: 33.415, Longitude: -111.79,
		Price: 412500, Bedrooms: 3, Bathrooms: 2, SquareFeet: 1480, PropertyType: "Single Family",
		ListingURL: "https://www.zillow.com/homes/1234-E-Main-St,-Mesa,-AZ-85201_rb/",
	}
}

func TestLookupFillsDraftAndCachesPerAddress(t *testing.T) {
	link := "https://www.redfin.com/AZ/Mesa/1234-E-Main-St-85201/home/987"
	sale := &fakeSale{rent: 2450, byAddress: map[string]Listing{"1234 E Main St, Mesa, AZ 85201": mesaLookupFixture()}}
	service := NewService(sale, &fakeStore{})

	draft, err := service.Lookup(context.Background(), link)
	if err != nil {
		t.Fatal(err)
	}
	if draft.Market != "PHX" || draft.Price != 412500 || draft.Bedrooms != 3 || draft.RentEstimate != 2450 ||
		draft.ListingURL != link || draft.ListingSite != "Redfin" || draft.Title != "1234 E Main St" {
		t.Fatalf("draft = %+v", draft)
	}
	if _, err := service.Lookup(context.Background(), link); err != nil {
		t.Fatal(err)
	}
	if sale.lookupCalls != 1 || sale.rentCalls != 1 {
		t.Fatalf("lookups = %d rents = %d, want one each", sale.lookupCalls, sale.rentCalls)
	}
}

func TestLookupOfTypedAddressLinksToZillow(t *testing.T) {
	sale := &fakeSale{byAddress: map[string]Listing{"1234 E Main St, Mesa, AZ 85201": mesaLookupFixture()}}
	draft, err := NewService(sale, &fakeStore{}).Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201")
	if err != nil {
		t.Fatal(err)
	}
	if draft.ListingSite != "Zillow" || !strings.HasPrefix(draft.ListingURL, "https://www.zillow.com/") {
		t.Fatalf("draft = %+v", draft)
	}
}

func TestLookupRejectsHomesOutsideTheMarkets(t *testing.T) {
	seattle := mesaLookupFixture()
	seattle.Latitude, seattle.Longitude = 47.6062, -122.3321
	sale := &fakeSale{byAddress: map[string]Listing{"1 Pike St, Seattle, WA 98101": seattle}}
	_, err := NewService(sale, &fakeStore{}).Lookup(context.Background(), "1 Pike St, Seattle, WA 98101")
	if !errors.Is(err, ErrInvalidListing) || !strings.Contains(err.Error(), "Phoenix") {
		t.Fatalf("err = %v", err)
	}
}

func TestLookupOfUnknownAddress(t *testing.T) {
	_, err := NewService(&fakeSale{}, &fakeStore{}).Lookup(context.Background(), "nowhere")
	if !errors.Is(err, ErrInvalidListing) {
		t.Fatalf("err = %v, want ErrInvalidListing", err)
	}
}

func TestLookupWithoutRentCastKey(t *testing.T) {
	_, err := NewService(nil, &fakeStore{}).Lookup(context.Background(), "12 Main St, Mesa, AZ")
	if !errors.Is(err, ErrLookupUnavailable) {
		t.Fatalf("err = %v, want ErrLookupUnavailable", err)
	}
}

func TestCreateKeepsAPhotoFromTheListingSite(t *testing.T) {
	store := &fakeStore{}
	input := validListing()
	input.ImageURL = "https://photos.zillowstatic.com/fp/abc-p_e.jpg"
	if _, err := NewService(nil, store).Create(context.Background(), uuid.New(), input); err != nil {
		t.Fatal(err)
	}
	if store.created[0].ImageURL != input.ImageURL {
		t.Fatalf("image url = %q", store.created[0].ImageURL)
	}
}

func TestCreateRejectsPhotosNotFromAListingSite(t *testing.T) {
	cases := map[string]string{
		"another site":     "https://evil.example.com/x.jpg",
		"a lookalike host": "https://zillowstatic.com.evil.example.com/x.jpg",
		"plain http":       "http://photos.zillowstatic.com/x.jpg",
		"credentials":      "https://user:pw@photos.zillowstatic.com/x.jpg",
		"an upload key":    "users/" + uuid.NewString() + "/" + uuid.NewString() + ".jpg",
	}
	for name, image := range cases {
		t.Run(name, func(t *testing.T) {
			input := validListing()
			input.ImageURL = image
			_, err := NewService(nil, &fakeStore{}).Create(context.Background(), uuid.New(), input)
			if !errors.Is(err, ErrInvalidListing) {
				t.Fatalf("err = %v, want ErrInvalidListing", err)
			}
		})
	}
}

type fakeImages struct {
	image string
	err   error
	asked []string
}

func (images *fakeImages) FindImage(ctx context.Context, listingURL string) (string, error) {
	images.asked = append(images.asked, listingURL)
	return images.image, images.err
}

func TestLookupCarriesThePhotoFromTheListingPage(t *testing.T) {
	link := "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/"
	sale := &fakeSale{rent: 2450, byAddress: map[string]Listing{"1234 E Main St Mesa, AZ 85201": mesaLookupFixture()}}
	images := &fakeImages{image: "https://photos.zillowstatic.com/fp/abc-p_e.jpg"}
	draft, err := NewService(sale, &fakeStore{}).WithImageFinder(images).Lookup(context.Background(), link)
	if err != nil {
		t.Fatal(err)
	}
	if draft.ImageURL != images.image || len(images.asked) != 1 || images.asked[0] != link {
		t.Fatalf("image = %q asked = %v", draft.ImageURL, images.asked)
	}
}

func TestLookupWithoutAPhotoStillSucceeds(t *testing.T) {
	link := "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/"
	sale := &fakeSale{rent: 2450, byAddress: map[string]Listing{"1234 E Main St Mesa, AZ 85201": mesaLookupFixture()}}
	images := &fakeImages{err: errors.New("blocked")}
	draft, err := NewService(sale, &fakeStore{}).WithImageFinder(images).Lookup(context.Background(), link)
	if err != nil || draft.ImageURL != "" {
		t.Fatalf("image = %q err = %v", draft.ImageURL, err)
	}
}

func TestSocialImageReadsTheListingPagePhoto(t *testing.T) {
	cases := map[string]string{
		"og image":          `<head><meta property="og:image" content="https://photos.zillowstatic.com/a.jpg"></head>`,
		"content first":     `<meta content="https://photos.zillowstatic.com/a.jpg" property="og:image"/>`,
		"escaped ampersand": `<meta property='og:image' content='https://photos.zillowstatic.com/a.jpg?x=1&amp;y=2'>`,
	}
	want := map[string]string{
		"og image":          "https://photos.zillowstatic.com/a.jpg",
		"content first":     "https://photos.zillowstatic.com/a.jpg",
		"escaped ampersand": "https://photos.zillowstatic.com/a.jpg?x=1&y=2",
	}
	for name, page := range cases {
		if got := socialImage(page); got != want[name] {
			t.Errorf("%s: got %q, want %q", name, got, want[name])
		}
	}
	if got := socialImage(`<meta name="description" content="nice home">`); got != "" {
		t.Errorf("page without a photo gave %q", got)
	}
}

type fakeGeocoder struct {
	place Place
	err   error
	calls int
}

func (geocoder *fakeGeocoder) Geocode(ctx context.Context, address string) (Place, error) {
	geocoder.calls++
	return geocoder.place, geocoder.err
}

func mesaPlace() Place {
	return Place{
		Address: "1234 E MAIN ST, MESA, AZ, 85201", Title: "1234 E MAIN ST", City: "Mesa", State: "AZ",
		ZipCode: "85201", Latitude: 33.415, Longitude: -111.79,
	}
}

func TestCreateAcceptsAListingWithNoLink(t *testing.T) {
	store := &fakeStore{}
	input := validListing()
	input.ListingURL = ""
	if _, err := NewService(nil, store).Create(context.Background(), uuid.New(), input); err != nil {
		t.Fatal(err)
	}
	if store.created[0].ListingURL != "" {
		t.Fatalf("listing url = %q", store.created[0].ListingURL)
	}
}

func TestLookupFallsBackToGeocoderWhenRentCastFails(t *testing.T) {
	sale := &fakeSale{err: errors.New("unexpected status 403")}
	service := NewService(sale, &fakeStore{}).WithGeocoder(&fakeGeocoder{place: mesaPlace()})
	draft, err := service.Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201")
	if err != nil {
		t.Fatal(err)
	}
	if draft.Market != "PHX" || draft.Price != 0 || draft.ListingURL != "" || draft.City != "Mesa" {
		t.Fatalf("draft = %+v", draft)
	}
}

func TestLookupFallsBackToGeocoderForHomesNotOnTheMarketYet(t *testing.T) {
	service := NewService(&fakeSale{}, &fakeStore{}).WithGeocoder(&fakeGeocoder{place: mesaPlace()})
	draft, err := service.Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201")
	if err != nil || draft.Latitude != 33.415 || draft.ListingSite != "" {
		t.Fatalf("draft = %+v, err = %v", draft, err)
	}
}

func TestLookupWorksWithoutRentCastKeyWhenGeocoderIsSet(t *testing.T) {
	service := NewService(nil, &fakeStore{}).WithGeocoder(&fakeGeocoder{place: mesaPlace()})
	if _, err := service.Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201"); err != nil {
		t.Fatal(err)
	}
}

func TestLookupKeepsTheListingLinkWhenOnlyTheGeocoderAnswered(t *testing.T) {
	link := "https://www.redfin.com/AZ/Mesa/1234-E-Main-St-85201/home/987"
	service := NewService(&fakeSale{err: errors.New("403")}, &fakeStore{}).WithGeocoder(&fakeGeocoder{place: mesaPlace()})
	draft, err := service.Lookup(context.Background(), link)
	if err != nil || draft.ListingURL != link || draft.ListingSite != "Redfin" {
		t.Fatalf("draft = %+v, err = %v", draft, err)
	}
}

func TestLookupReportsUnknownAddressWhenGeocoderFindsNothing(t *testing.T) {
	service := NewService(&fakeSale{}, &fakeStore{}).WithGeocoder(&fakeGeocoder{err: ErrNotFound})
	if _, err := service.Lookup(context.Background(), "nowhere"); !errors.Is(err, ErrInvalidListing) {
		t.Fatalf("err = %v", err)
	}
}

func TestLookupReportsUnavailableWhenBothSourcesFail(t *testing.T) {
	service := NewService(&fakeSale{err: errors.New("403")}, &fakeStore{}).WithGeocoder(&fakeGeocoder{err: errors.New("down")})
	if _, err := service.Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201"); !errors.Is(err, ErrLookupUnavailable) {
		t.Fatalf("err = %v", err)
	}
}

func failingRentLookup(t *testing.T) (*Service, *fakeSale, *time.Time) {
	t.Helper()
	sale := &fakeSale{
		rent: 999, rentErr: errors.New("rentcast down"),
		byAddress: map[string]Listing{"1234 E Main St, Mesa, AZ 85201": mesaLookupFixture()},
	}
	service := NewService(sale, &fakeStore{})
	now := time.Date(2026, 11, 15, 12, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return now }
	return service, sale, &now
}

func lookupRent(t *testing.T, service *Service) int {
	t.Helper()
	draft, err := service.Lookup(context.Background(), "1234 E Main St, Mesa, AZ 85201")
	if err != nil {
		t.Fatal(err)
	}
	return draft.RentEstimate
}

func TestLookupIgnoresTheAmountReturnedWithAFailedRentEstimate(t *testing.T) {
	service, _, _ := failingRentLookup(t)

	if rent := lookupRent(t, service); rent != 0 {
		t.Fatalf("rent = %d, want 0 when the estimate failed", rent)
	}
}

func TestLookupRetriesAFailedRentEstimateAfterRetryAfter(t *testing.T) {
	service, sale, now := failingRentLookup(t)
	lookupRent(t, service)
	sale.rent, sale.rentErr = 2450, nil
	*now = now.Add(retryAfter)

	if rent := lookupRent(t, service); rent != 2450 {
		t.Fatalf("rent = %d, want 2450 after the retry", rent)
	}
	if rent := lookupRent(t, service); rent != 2450 {
		t.Fatalf("rent = %d, want the retried estimate cached", rent)
	}
	if sale.lookupCalls != 1 || sale.rentCalls != 2 {
		t.Fatalf("lookups = %d rents = %d, want 1 and 2", sale.lookupCalls, sale.rentCalls)
	}
}

func TestLookupDoesNotAskAgainForAFailedRentEstimateBeforeRetryAfter(t *testing.T) {
	service, sale, now := failingRentLookup(t)
	lookupRent(t, service)
	*now = now.Add(retryAfter - time.Second)
	lookupRent(t, service)

	if sale.lookupCalls != 1 || sale.rentCalls != 1 {
		t.Fatalf("lookups = %d rents = %d, want one each while backing off", sale.lookupCalls, sale.rentCalls)
	}
}

func TestLookupBacksOffAgainWhenTheRentRetryAlsoFails(t *testing.T) {
	service, sale, now := failingRentLookup(t)
	lookupRent(t, service)
	*now = now.Add(retryAfter)
	lookupRent(t, service)
	*now = now.Add(retryAfter - time.Second)
	lookupRent(t, service)

	if sale.rentCalls != 2 {
		t.Fatalf("rents = %d, want 2", sale.rentCalls)
	}
	*now = now.Add(time.Second)
	lookupRent(t, service)
	if sale.lookupCalls != 1 || sale.rentCalls != 3 {
		t.Fatalf("lookups = %d rents = %d, want 1 and 3", sale.lookupCalls, sale.rentCalls)
	}
}

func TestLookupRentRetryDoesNotExtendTheCachedAddress(t *testing.T) {
	service, sale, now := failingRentLookup(t)
	lookupRent(t, service)
	sale.rent, sale.rentErr = 2450, nil
	*now = now.Add(rentTTL - time.Hour)
	lookupRent(t, service)
	*now = now.Add(time.Hour)
	lookupRent(t, service)

	if sale.lookupCalls != 2 {
		t.Fatalf("lookups = %d, want the address fetched again once its own rentTTL passed", sale.lookupCalls)
	}
}

func TestLookupCachesASuccessfulRentEstimateOfZero(t *testing.T) {
	service, sale, now := failingRentLookup(t)
	sale.rent, sale.rentErr = 0, nil
	lookupRent(t, service)
	*now = now.Add(retryAfter)
	lookupRent(t, service)

	if sale.lookupCalls != 1 || sale.rentCalls != 1 {
		t.Fatalf("lookups = %d rents = %d, want one each", sale.lookupCalls, sale.rentCalls)
	}
}

type overlappingRentSale struct {
	*fakeSale
	duringFirstEstimate func()
}

func (sale *overlappingRentSale) RentEstimate(ctx context.Context, listing Listing) (int, error) {
	sale.rentCalls++
	if sale.rentCalls == 1 {
		sale.duringFirstEstimate()
		return 0, errors.New("rentcast timed out")
	}
	return 2450, nil
}

func TestLookupKeepsASuccessfulRentWhenAnOverlappingEstimateFailsLater(t *testing.T) {
	sale := &overlappingRentSale{fakeSale: &fakeSale{
		byAddress: map[string]Listing{"1234 E Main St, Mesa, AZ 85201": mesaLookupFixture()},
	}}
	service := NewService(sale, &fakeStore{})
	var overlapping int
	sale.duringFirstEstimate = func() { overlapping = lookupRent(t, service) }

	first := lookupRent(t, service)
	later := lookupRent(t, service)

	if overlapping != 2450 || first != 2450 || later != 2450 {
		t.Fatalf("rents = %d, %d, %d, want 2450 for all", overlapping, first, later)
	}
}
