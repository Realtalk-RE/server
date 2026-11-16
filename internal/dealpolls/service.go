package dealpolls

import (
	"context"
	"net/url"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/google/uuid"
)

// Service validates requests and hands them to the store.
type Service struct {
	store Store
	now   func() time.Time
	newID func() uuid.UUID
}

// NewService returns a service backed by store.
func NewService(store Store) *Service {
	return &Service{store: store, now: time.Now, newID: uuid.New}
}

// Now is the service's clock, for views that need "days left".
func (service *Service) Now() time.Time { return service.now() }

// List returns polls, newest first, optionally narrowed to one market.
func (service *Service) List(ctx context.Context, viewer uuid.UUID, market string, limit int) ([]Poll, error) {
	market = strings.ToUpper(strings.TrimSpace(market))
	if market != "" && !Markets[market] {
		return nil, invalid("market must be one of the markets RealTalk covers")
	}
	switch {
	case limit <= 0:
		limit = DefaultLimit
	case limit > MaxLimit:
		limit = MaxLimit
	}
	return service.store.List(ctx, viewer, market, limit)
}

// Get returns one poll.
func (service *Service) Get(ctx context.Context, viewer, id uuid.UUID) (Poll, error) {
	return service.store.Get(ctx, viewer, id)
}

// Create validates and stores a member's poll, then returns it.
func (service *Service) Create(ctx context.Context, actor uuid.UUID, input NewPoll) (Poll, error) {
	record, err := service.buildRecord(actor, input)
	if err != nil {
		return Poll{}, err
	}
	if err := service.store.Create(ctx, record); err != nil {
		return Poll{}, err
	}
	return service.store.Get(ctx, actor, record.ID)
}

// Delete removes the actor's own poll.
func (service *Service) Delete(ctx context.Context, actor, id uuid.UUID) error {
	return service.store.Delete(ctx, actor, id)
}

// Vote records or changes the actor's answer. Changing it clears a reason
// written for the old answer.
func (service *Service) Vote(ctx context.Context, actor, id uuid.UUID, answer Answer) (Poll, error) {
	answer = Answer(strings.ToLower(strings.TrimSpace(string(answer))))
	if !answer.Valid() {
		return Poll{}, invalid("answer must be buy, pass or counter")
	}
	if err := service.store.Vote(ctx, actor, id, answer, service.now()); err != nil {
		return Poll{}, err
	}
	return service.store.Get(ctx, actor, id)
}

// Unvote takes the actor's vote (and reason) back.
func (service *Service) Unvote(ctx context.Context, actor, id uuid.UUID) (Poll, error) {
	if err := service.store.Unvote(ctx, actor, id, service.now()); err != nil {
		return Poll{}, err
	}
	return service.store.Get(ctx, actor, id)
}

// SetReason saves the actor's one-line "why" on their vote. Empty text
// clears it.
func (service *Service) SetReason(ctx context.Context, actor, id uuid.UUID, text string) (Poll, error) {
	text = strings.Join(strings.Fields(text), " ")
	if utf8.RuneCountInString(text) > 280 {
		return Poll{}, invalid("a reason is at most 280 characters")
	}
	if err := service.store.SetReason(ctx, actor, id, text, service.now()); err != nil {
		return Poll{}, err
	}
	return service.store.Get(ctx, actor, id)
}

func (service *Service) buildRecord(actor uuid.UUID, input NewPoll) (PollRecord, error) {
	market := strings.ToUpper(strings.TrimSpace(input.Market))
	prompt := strings.TrimSpace(input.Prompt)
	property := input.Property
	property.ListingID = strings.TrimSpace(property.ListingID)
	property.Image = strings.TrimSpace(property.Image)
	property.ImageAlt = strings.TrimSpace(property.ImageAlt)
	property.Specs = strings.TrimSpace(property.Specs)
	days := input.Days
	if days == 0 {
		days = DefaultDays
	}

	switch {
	case !Markets[market]:
		return PollRecord{}, invalid("market must be one of the markets RealTalk covers")
	case prompt == "" || utf8.RuneCountInString(prompt) > 280:
		return PollRecord{}, invalid("the question must be 1-280 characters")
	case property.Price <= 0 || property.Price > 100_000_000:
		return PollRecord{}, invalid("the home needs a price")
	case property.OriginalPrice != 0 && (property.OriginalPrice <= property.Price || property.OriginalPrice > 100_000_000):
		return PollRecord{}, invalid("the original price must be higher than the price, or 0")
	case utf8.RuneCountInString(property.Specs) > 120:
		return PollRecord{}, invalid("specs are at most 120 characters")
	case utf8.RuneCountInString(property.ImageAlt) > 200:
		return PollRecord{}, invalid("image description is at most 200 characters")
	case len(property.ListingID) > 200:
		return PollRecord{}, invalid("listing id is too long")
	case property.Image != "" && !validImageURL(property.Image):
		return PollRecord{}, invalid("the image must be a site path or an https link")
	case days < 1 || days > MaxDays:
		return PollRecord{}, invalid("a poll stays open 1-14 days")
	}
	now := service.now()
	return PollRecord{
		ID:       service.newID(),
		AuthorID: actor,
		Market:   market,
		Prompt:   prompt,
		Property: property,
		Created:  now,
		Closes:   now.Add(time.Duration(days) * 24 * time.Hour),
	}, nil
}

// validImageURL accepts a site path ("/design/homes/x.svg") or an https URL.
func validImageURL(raw string) bool {
	if len(raw) > 2048 {
		return false
	}
	if strings.HasPrefix(raw, "/") && !strings.HasPrefix(raw, "//") {
		return true
	}
	parsed, err := url.Parse(raw)
	return err == nil && parsed.Scheme == "https" && parsed.Host != ""
}
