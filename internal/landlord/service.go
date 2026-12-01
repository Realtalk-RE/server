package landlord

import (
	"context"
	"crypto/rand"
	"encoding/base64"
	"net/url"
	"regexp"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/google/uuid"
)

// Service validates requests and hands them to the store.
type Service struct {
	store    Store
	now      func() time.Time
	newID    func() uuid.UUID
	newToken func() (string, error)
}

// NewService returns a service backed by store.
func NewService(store Store) *Service {
	return &Service{store: store, now: time.Now, newID: uuid.New, newToken: randomToken}
}

// randomToken is 16 random bytes, url-safe: unguessable, so the link itself
// is the only key to a shared deal.
func randomToken() (string, error) {
	buf := make([]byte, 16)
	if _, err := rand.Read(buf); err != nil {
		return "", err
	}
	return base64.RawURLEncoding.EncodeToString(buf), nil
}

func clean(value string) string { return strings.Join(strings.Fields(value), " ") }

func runes(value string) int { return utf8.RuneCountInString(value) }

// M A N A G E R S --------------------------------- //

// Managers lists one market's managers, most-reviewed first.
func (service *Service) Managers(ctx context.Context, viewer uuid.UUID, market string) ([]Manager, error) {
	market = strings.ToUpper(strings.TrimSpace(market))
	if !Markets[market] {
		return nil, invalid("market must be one of the markets RealTalk covers")
	}
	return service.store.ListManagers(ctx, viewer, market)
}

// AddManager lists a new company in a market.
func (service *Service) AddManager(ctx context.Context, actor uuid.UUID, input NewManager) (Manager, error) {
	input.Market = strings.ToUpper(strings.TrimSpace(input.Market))
	input.Name, input.Area, input.Fees = clean(input.Name), clean(input.Area), clean(input.Fees)
	switch {
	case !Markets[input.Market]:
		return Manager{}, invalid("market must be one of the markets RealTalk covers")
	case runes(input.Name) < 2 || runes(input.Name) > 120:
		return Manager{}, invalid("company name must be 2-120 characters")
	case runes(input.Area) > 120:
		return Manager{}, invalid("area is at most 120 characters")
	case runes(input.Fees) > 120:
		return Manager{}, invalid("fees are at most 120 characters")
	}
	id := service.newID()
	if err := service.store.CreateManager(ctx, actor, id, input, service.now()); err != nil {
		return Manager{}, err
	}
	return service.store.GetManager(ctx, actor, id)
}

// Review saves (or replaces) the actor's review of a manager.
func (service *Service) Review(ctx context.Context, actor, managerID uuid.UUID, input NewReview) (Manager, error) {
	input.Body = strings.TrimSpace(input.Body)
	for _, score := range []int{input.PaysOnTime, input.NoSurpriseFees, input.AnswersFast, input.GoodTenants} {
		if score < 1 || score > 5 {
			return Manager{}, invalid("every rating is 1 to 5")
		}
	}
	switch {
	case input.Doors < 1 || input.Doors > 1000:
		return Manager{}, invalid("doors must be 1-1000")
	case input.Months < 1 || input.Months > 600:
		return Manager{}, invalid("months with them must be 1-600")
	case input.LateMonths < 0 || input.LateMonths > input.Months:
		return Manager{}, invalid("months paid late must be between 0 and months with them")
	case runes(input.Body) > 600:
		return Manager{}, invalid("a review is at most 600 characters")
	}
	if err := service.store.SaveReview(ctx, actor, managerID, input, service.now()); err != nil {
		return Manager{}, err
	}
	return service.store.GetManager(ctx, actor, managerID)
}

// DeleteReview takes the actor's review back.
func (service *Service) DeleteReview(ctx context.Context, actor, managerID uuid.UUID) (Manager, error) {
	if err := service.store.DeleteReview(ctx, actor, managerID); err != nil {
		return Manager{}, err
	}
	return service.store.GetManager(ctx, actor, managerID)
}

// P R I C E S ------------------------------------- //

var zipPattern = regexp.MustCompile(`^[0-9]{5}$`)

// ServiceLabel names a service id, "" when unknown.
func ServiceLabel(id string) string {
	for _, service := range Services {
		if service.ID == id {
			return service.Label
		}
	}
	return ""
}

// PriceZips lists zips with something to show.
func (service *Service) PriceZips(ctx context.Context) ([]ZipSummary, error) {
	return service.store.PriceZips(ctx)
}

// Prices returns one zip's aggregates, in Services order.
func (service *Service) Prices(ctx context.Context, zip string) ([]PriceLine, error) {
	zip = strings.TrimSpace(zip)
	if !zipPattern.MatchString(zip) {
		return nil, invalid("zip must be 5 digits")
	}
	lines, err := service.store.PriceSummary(ctx, zip)
	if err != nil {
		return nil, err
	}
	order := map[string]int{}
	for i, s := range Services {
		order[s.ID] = i
	}
	sorted := make([]PriceLine, len(lines))
	copy(sorted, lines)
	for i := 1; i < len(sorted); i++ {
		for j := i; j > 0 && order[sorted[j].Service] < order[sorted[j-1].Service]; j-- {
			sorted[j], sorted[j-1] = sorted[j-1], sorted[j]
		}
	}
	return sorted, nil
}

func (service *Service) ReportPrice(ctx context.Context, actor uuid.UUID, zip, serviceID string, amount int, paidOn string) (uuid.UUID, error) {
	zip, serviceID = strings.TrimSpace(zip), strings.TrimSpace(serviceID)
	now := service.now()
	day, err := time.Parse("2006-01-02", strings.TrimSpace(paidOn))
	switch {
	case !zipPattern.MatchString(zip):
		return uuid.Nil, invalid("zip must be 5 digits")
	case ServiceLabel(serviceID) == "":
		return uuid.Nil, invalid("unknown service")
	case amount < 0 || amount > 1_000_000:
		return uuid.Nil, invalid("amount must be $0-$1,000,000")
	case err != nil:
		return uuid.Nil, invalid("paid on must be a date like 2026-11-02")
	case day.After(now):
		return uuid.Nil, invalid("paid on can't be in the future")
	case day.Before(now.AddDate(-2, 0, 0)):
		return uuid.Nil, invalid("only prices from the last two years count")
	}
	report := PriceReport{
		ID: service.newID(), Author: actor, Zip: zip, Service: serviceID, Amount: amount, PaidOn: day, Created: now,
	}
	if err := service.store.CreatePriceReport(ctx, report); err != nil {
		return uuid.Nil, err
	}
	return report.ID, nil
}

func (service *Service) DeletePriceReport(ctx context.Context, actor uuid.UUID, id string) error {
	reportID, err := uuid.Parse(id)
	if err != nil {
		return ErrNotFound
	}
	return service.store.DeletePriceReport(ctx, actor, reportID)
}

// S H A R E D   D E A L S ------------------------- //

var phonePattern = regexp.MustCompile(`^\+?[0-9]{7,15}$`)

// ShareDeal stores a deal and returns it with its link token.
func (service *Service) ShareDeal(ctx context.Context, actor uuid.UUID, input NewSharedDeal) (SharedDeal, error) {
	input.SenderName, input.Statement, input.Caption = clean(input.SenderName), clean(input.Statement), clean(input.Caption)
	input.Image, input.ImageAlt = strings.TrimSpace(input.Image), clean(input.ImageAlt)
	input.Phone = strings.NewReplacer(" ", "", "-", "", "(", "", ")", "", ".", "").Replace(input.Phone)
	switch {
	case runes(input.SenderName) < 1 || runes(input.SenderName) > 40:
		return SharedDeal{}, invalid("your name must be 1-40 characters")
	case runes(input.Statement) < 1 || runes(input.Statement) > 200:
		return SharedDeal{}, invalid("the headline must be 1-200 characters")
	case runes(input.Caption) > 400:
		return SharedDeal{}, invalid("the note is at most 400 characters")
	case input.Phone != "" && !phonePattern.MatchString(input.Phone):
		return SharedDeal{}, invalid("phone must be 7-15 digits")
	case input.Image != "" && !validImageURL(input.Image):
		return SharedDeal{}, invalid("the image must be a site path or an https link")
	case runes(input.ImageAlt) > 200:
		return SharedDeal{}, invalid("image description is at most 200 characters")
	case len(input.Breakdown) > 6:
		return SharedDeal{}, invalid("at most 6 lines in the breakdown")
	}
	for i, line := range input.Breakdown {
		line.Label, line.Value = clean(line.Label), clean(line.Value)
		if runes(line.Label) < 1 || runes(line.Label) > 60 || runes(line.Value) < 1 || runes(line.Value) > 30 {
			return SharedDeal{}, invalid("each breakdown line needs a label (up to 60) and a value (up to 30)")
		}
		input.Breakdown[i] = line
	}
	token, err := service.newToken()
	if err != nil {
		return SharedDeal{}, err
	}
	now := service.now()
	deal := SharedDeal{
		ID: service.newID(), Token: token, AuthorID: actor,
		SenderName: input.SenderName, Phone: input.Phone, Image: input.Image, ImageAlt: input.ImageAlt,
		Statement: input.Statement, Breakdown: input.Breakdown, Caption: input.Caption,
		CreatedAt: now, ExpiresAt: now.Add(SharedDealTTL),
	}
	if deal.Breakdown == nil {
		deal.Breakdown = []Line{}
	}
	if err := service.store.CreateSharedDeal(ctx, deal); err != nil {
		return SharedDeal{}, err
	}
	return deal, nil
}

var tokenPattern = regexp.MustCompile(`^[A-Za-z0-9_-]{22,64}$`)

// SharedDeal returns a live shared deal by its token.
func (service *Service) SharedDeal(ctx context.Context, token string) (SharedDeal, error) {
	if !tokenPattern.MatchString(token) {
		return SharedDeal{}, ErrNotFound
	}
	deal, err := service.store.GetSharedDeal(ctx, token)
	if err != nil {
		return SharedDeal{}, err
	}
	if !service.now().Before(deal.ExpiresAt) {
		return SharedDeal{}, ErrNotFound
	}
	return deal, nil
}

// UnshareDeal deletes the actor's own shared deal.
func (service *Service) UnshareDeal(ctx context.Context, actor uuid.UUID, token string) error {
	if !tokenPattern.MatchString(token) {
		return ErrNotFound
	}
	return service.store.DeleteSharedDeal(ctx, actor, token)
}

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
