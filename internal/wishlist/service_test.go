package wishlist

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

type memoryStore struct {
	items map[uuid.UUID][]Item
}

func newMemoryStore() *memoryStore { return &memoryStore{items: map[uuid.UUID][]Item{}} }

func (store *memoryStore) List(ctx context.Context, actor uuid.UUID) ([]Item, error) {
	saved := store.items[actor]
	ordered := make([]Item, 0, len(saved))
	for index := len(saved) - 1; index >= 0; index-- {
		ordered = append(ordered, saved[index])
	}
	return ordered, nil
}

func (store *memoryStore) Save(ctx context.Context, actor uuid.UUID, item Item, limit int) error {
	for index, existing := range store.items[actor] {
		if existing.ListingID == item.ListingID {
			store.items[actor][index] = item
			return nil
		}
	}
	if len(store.items[actor]) >= limit {
		return ErrFull
	}
	store.items[actor] = append(store.items[actor], item)
	return nil
}

func (store *memoryStore) Remove(ctx context.Context, actor uuid.UUID, listingID string) error {
	kept := store.items[actor][:0:0]
	for _, existing := range store.items[actor] {
		if existing.ListingID != listingID {
			kept = append(kept, existing)
		}
	}
	store.items[actor] = kept
	return nil
}

func home(id string) Item {
	return Item{ListingID: id, Market: MarketPhoenix, Title: "12 Elm St", Specs: "3 bd · 2 ba · Mesa", Price: 425000}
}

func TestSavingAHomeAddsItToTheWishlist(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	ravi := uuid.New()
	items, err := service.Save(context.Background(), ravi, home("a"))
	if err != nil {
		t.Fatal(err)
	}
	if len(items) != 1 || items[0].ListingID != "a" || items[0].Price != 425000 {
		t.Fatalf("items = %+v", items)
	}
}

func TestSavingTheSameHomeTwiceKeepsOneCopyWithTheLatestPrice(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	ravi := uuid.New()
	_, _ = service.Save(context.Background(), ravi, home("a"))
	cut := home("a")
	cut.Price = 399000
	items, err := service.Save(context.Background(), ravi, cut)
	if err != nil || len(items) != 1 || items[0].Price != 399000 {
		t.Fatalf("items = %+v, err = %v", items, err)
	}
}

func TestEachMemberHasTheirOwnWishlist(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	ravi, dana := uuid.New(), uuid.New()
	_, _ = service.Save(context.Background(), ravi, home("a"))
	items, _ := service.List(context.Background(), dana)
	if len(items) != 0 {
		t.Fatalf("dana sees %+v", items)
	}
}

func TestNewestSavedHomeComesFirst(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	ravi := uuid.New()
	_, _ = service.Save(context.Background(), ravi, home("a"))
	items, _ := service.Save(context.Background(), ravi, home("b"))
	if len(items) != 2 || items[0].ListingID != "b" {
		t.Fatalf("items = %+v", items)
	}
}

func TestRemoveTakesTheHomeOffTheWishlist(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	ravi := uuid.New()
	_, _ = service.Save(context.Background(), ravi, home("a"))
	items, err := service.Remove(context.Background(), ravi, "a")
	if err != nil || len(items) != 0 {
		t.Fatalf("items = %+v, err = %v", items, err)
	}
}

func TestRemovingAHomeThatWasNeverSavedIsFine(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	if _, err := service.Remove(context.Background(), uuid.New(), "ghost"); err != nil {
		t.Fatal(err)
	}
}

func TestSaveStampsTheTimeItWasSaved(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	at := time.Date(2026, 12, 3, 9, 0, 0, 0, time.UTC)
	service.now = func() time.Time { return at }
	items, _ := service.Save(context.Background(), uuid.New(), home("a"))
	if !items[0].SavedAt.Equal(at) {
		t.Fatalf("saved at %v", items[0].SavedAt)
	}
}

func TestSaveRejectsBadInput(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	cases := map[string]func(*Item){
		"blank id":       func(item *Item) { item.ListingID = "  " },
		"unknown market": func(item *Item) { item.Market = "NYC" },
		"free home":      func(item *Item) { item.Price = 0 },
		"long title":     func(item *Item) { item.Title = strings.Repeat("a", 201) },
		"long specs":     func(item *Item) { item.Specs = strings.Repeat("a", 121) },
		"long image":     func(item *Item) { item.Image = strings.Repeat("a", 2049) },
	}
	for name, spoil := range cases {
		item := home("a")
		spoil(&item)
		if _, err := service.Save(context.Background(), uuid.New(), item); err == nil {
			t.Errorf("%s accepted", name)
		}
	}
}

func TestSaveNormalisesMarketCaseAndSpace(t *testing.T) {
	service := NewWishlistService(newMemoryStore())
	item := home(" a ")
	item.Market = " phx "
	items, err := service.Save(context.Background(), uuid.New(), item)
	if err != nil || items[0].Market != MarketPhoenix || items[0].ListingID != "a" {
		t.Fatalf("items = %+v, err = %v", items, err)
	}
}

func TestAFullWishlistRefusesAnotherHomeButStillUpdatesASavedOne(t *testing.T) {
	store := newMemoryStore()
	service := NewWishlistService(store)
	ravi := uuid.New()
	for index := 0; index < MaxItems; index++ {
		store.items[ravi] = append(store.items[ravi], home(uuid.NewString()))
	}
	if _, err := service.Save(context.Background(), ravi, home("one-more")); err != ErrFull {
		t.Fatalf("err = %v, want ErrFull", err)
	}
	saved := store.items[ravi][0]
	saved.Price++
	if _, err := service.Save(context.Background(), ravi, saved); err != nil {
		t.Fatalf("update of saved home: %v", err)
	}
}

func newMux(service *WishlistService) *http.ServeMux {
	mux := http.NewServeMux()
	NewHTTPHandler(service).Routes(mux)
	return mux
}

func signedIn(request *http.Request, actor uuid.UUID) *http.Request {
	return request.WithContext(accounts.WithUserID(context.Background(), actor))
}

func TestHTTPNeedsASession(t *testing.T) {
	mux := newMux(NewWishlistService(newMemoryStore()))
	for _, method := range []string{http.MethodGet, http.MethodPut, http.MethodDelete} {
		path := "/api/v1/wishlist"
		if method != http.MethodGet {
			path += "/a"
		}
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, httptest.NewRequest(method, path, strings.NewReader("{}")))
		if response.Code != http.StatusUnauthorized {
			t.Errorf("%s status = %d, want 401", method, response.Code)
		}
	}
}

func TestHTTPSaveListRemoveRoundTrip(t *testing.T) {
	mux := newMux(NewWishlistService(newMemoryStore()))
	ravi := uuid.New()
	body := `{"market":"PHX","title":"12 Elm St","specs":"3 bd","image":"","price":425000}`

	save := signedIn(httptest.NewRequest(http.MethodPut, "/api/v1/wishlist/a", strings.NewReader(body)), ravi)
	saved := httptest.NewRecorder()
	mux.ServeHTTP(saved, save)
	if saved.Code != http.StatusOK {
		t.Fatalf("save status = %d: %s", saved.Code, saved.Body)
	}

	var listed struct {
		Items []map[string]any `json:"items"`
	}
	list := httptest.NewRecorder()
	mux.ServeHTTP(list, signedIn(httptest.NewRequest(http.MethodGet, "/api/v1/wishlist", nil), ravi))
	if err := json.Unmarshal(list.Body.Bytes(), &listed); err != nil || len(listed.Items) != 1 || listed.Items[0]["listing_id"] != "a" {
		t.Fatalf("list = %s, err = %v", list.Body, err)
	}

	removed := httptest.NewRecorder()
	mux.ServeHTTP(removed, signedIn(httptest.NewRequest(http.MethodDelete, "/api/v1/wishlist/a", nil), ravi))
	if err := json.Unmarshal(removed.Body.Bytes(), &listed); err != nil || len(listed.Items) != 0 {
		t.Fatalf("after remove = %s, err = %v", removed.Body, err)
	}
}

func TestHTTPRejectsBadSaves(t *testing.T) {
	mux := newMux(NewWishlistService(newMemoryStore()))
	ravi := uuid.New()
	for name, body := range map[string]string{
		"unknown market": `{"market":"NYC","title":"x","specs":"","image":"","price":1}`,
		"unknown field":  `{"market":"PHX","title":"x","specs":"","image":"","price":1,"owner":"me"}`,
		"not json":       `nope`,
	} {
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, signedIn(httptest.NewRequest(http.MethodPut, "/api/v1/wishlist/a", strings.NewReader(body)), ravi))
		if response.Code != http.StatusBadRequest {
			t.Errorf("%s status = %d, want 400", name, response.Code)
		}
	}
}

func TestHTTPFullWishlistIsAConflict(t *testing.T) {
	store := newMemoryStore()
	ravi := uuid.New()
	for index := 0; index < MaxItems; index++ {
		store.items[ravi] = append(store.items[ravi], home(uuid.NewString()))
	}
	mux := newMux(NewWishlistService(store))
	body := `{"market":"PHX","title":"x","specs":"","image":"","price":1}`
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, signedIn(httptest.NewRequest(http.MethodPut, "/api/v1/wishlist/new", strings.NewReader(body)), ravi))
	if response.Code != http.StatusConflict {
		t.Fatalf("status = %d, want 409", response.Code)
	}
}
