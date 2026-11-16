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
	store.listings = append(store.listings, Listing{ID: record.ID.String(), Source: SourceMember, Market: record.Market, Title: record.Title})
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
		"no link":             func(l *NewListing) { l.ListingURL = "" },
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
