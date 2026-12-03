package wishlist

import (
	"context"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/google/uuid"
)

type WishlistService struct {
	store Store
	now   func() time.Time
}

func NewWishlistService(store Store) *WishlistService {
	return &WishlistService{store: store, now: time.Now}
}

func (service *WishlistService) List(ctx context.Context, actor uuid.UUID) ([]Item, error) {
	return service.store.List(ctx, actor)
}

func (service *WishlistService) Save(ctx context.Context, actor uuid.UUID, item Item) ([]Item, error) {
	item, err := validateItemInput(item)
	if err != nil {
		return nil, err
	}
	item.SavedAt = service.now()
	if err := service.store.Save(ctx, actor, item, MaxItems); err != nil {
		return nil, err
	}
	return service.store.List(ctx, actor)
}

func (service *WishlistService) Remove(ctx context.Context, actor uuid.UUID, listingID string) ([]Item, error) {
	listingID, err := validateListingID(listingID)
	if err != nil {
		return nil, err
	}
	if err := service.store.Remove(ctx, actor, listingID); err != nil {
		return nil, err
	}
	return service.store.List(ctx, actor)
}

func validateListingID(listingID string) (string, error) {
	listingID = strings.TrimSpace(listingID)
	if listingID == "" || utf8.RuneCountInString(listingID) > maxListingIDRune {
		return "", validationError{message: "listing id is required"}
	}
	return listingID, nil
}

func validateMarket(market Market) (Market, error) {
	market = Market(strings.ToUpper(strings.TrimSpace(string(market))))
	for _, known := range AllMarkets {
		if market == known {
			return market, nil
		}
	}
	return "", validationError{message: "market must be one RealTalk covers"}
}

func validateItemInput(item Item) (Item, error) {
	listingID, err := validateListingID(item.ListingID)
	if err != nil {
		return Item{}, err
	}
	market, err := validateMarket(item.Market)
	if err != nil {
		return Item{}, err
	}
	title := strings.TrimSpace(item.Title)
	specs := strings.TrimSpace(item.Specs)
	image := strings.TrimSpace(item.Image)
	switch {
	case item.Price <= 0:
		return Item{}, validationError{message: "price must be more than zero"}
	case utf8.RuneCountInString(title) > maxTitleRunes:
		return Item{}, validationError{message: "title is too long"}
	case utf8.RuneCountInString(specs) > maxSpecsRunes:
		return Item{}, validationError{message: "specs are too long"}
	case len(image) > maxImageBytes:
		return Item{}, validationError{message: "image link is too long"}
	}
	return Item{
		ListingID: listingID,
		Market:    market,
		Title:     title,
		Specs:     specs,
		Image:     image,
		Price:     item.Price,
	}, nil
}
