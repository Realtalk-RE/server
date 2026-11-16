package market

import (
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"net/http"
	"time"
)

// ProfileText is a market's editorial part: the plain-English read, and
// the two figures RealTalk has no automatic source for yet. A figure is
// only shown with its source; leave both empty until there is one.
type ProfileText struct {
	Code              Code     `json:"code"`
	Plain             string   `json:"plain"`
	PropertyTaxRate   *float64 `json:"property_tax_rate"` // effective rate, percent of value per year
	PropertyTaxSource string   `json:"property_tax_source"`
	CrimePer1000      *float64 `json:"crime_per_1000"`
	CrimeSource       string   `json:"crime_source"`
}

//go:embed profiles.json
var profilesJSON []byte

// DefaultProfiles is the checked-in profiles.json, one entry per market in
// the web app's menu.
func DefaultProfiles() ([]ProfileText, error) {
	var profiles []ProfileText
	if err := json.Unmarshal(profilesJSON, &profiles); err != nil {
		return nil, fmt.Errorf("parse profiles.json: %w", err)
	}
	for i, profile := range profiles {
		if _, ok := Markets[profile.Code]; !ok {
			return nil, fmt.Errorf("profiles.json entry %d: unknown market %q", i, profile.Code)
		}
		if (profile.PropertyTaxRate != nil) != (profile.PropertyTaxSource != "") {
			return nil, fmt.Errorf("profiles.json entry %d: property_tax_rate needs a property_tax_source", i)
		}
		if (profile.CrimePer1000 != nil) != (profile.CrimeSource != "") {
			return nil, fmt.Errorf("profiles.json entry %d: crime_per_1000 needs a crime_source", i)
		}
	}
	return profiles, nil
}

// Profile is one market as the profile and compare screens show it.
type Profile struct {
	Market       Market
	Text         ProfileText
	MedianPrice  float64   // typical home value, latest month; 0 when unknown
	PriceMonth   time.Time // the month MedianPrice is for
	MedianRent   float64   // latest month; 0 when unknown
	RentMonth    time.Time
	RentGrowth1y *float64 // percent change from 12 months earlier; nil when unknown
}

// SeriesSource is a monthly per-metro series. MarketService satisfies it.
type SeriesSource interface {
	Series(ctx context.Context, market Market) []Point
}

// ProfileService builds profiles from the editorial text plus Zillow's rent
// (ZORI) and home value (ZHVI) series.
type ProfileService struct {
	texts  []ProfileText
	rents  SeriesSource
	values SeriesSource
}

// NewProfileService returns a service over texts.
func NewProfileService(texts []ProfileText, rents, values SeriesSource) *ProfileService {
	return &ProfileService{texts: texts, rents: rents, values: values}
}

// Profiles returns every profiled market, in profiles.json order.
func (service *ProfileService) Profiles(ctx context.Context) []Profile {
	profiles := make([]Profile, 0, len(service.texts))
	for _, text := range service.texts {
		profiles = append(profiles, service.build(ctx, text))
	}
	return profiles
}

// Profile returns one market's profile, or ErrUnknownMarket.
func (service *ProfileService) Profile(ctx context.Context, code Code) (Profile, error) {
	for _, text := range service.texts {
		if text.Code == code {
			return service.build(ctx, text), nil
		}
	}
	return Profile{}, ErrUnknownMarket
}

func (service *ProfileService) build(ctx context.Context, text ProfileText) Profile {
	market := Markets[text.Code]
	profile := Profile{Market: market, Text: text}
	if rents := service.rents.Series(ctx, market); len(rents) > 0 {
		last := rents[len(rents)-1]
		profile.MedianRent, profile.RentMonth = last.Value, last.Month
		profile.RentGrowth1y = yearOverYear(rents)
	}
	if values := service.values.Series(ctx, market); len(values) > 0 {
		last := values[len(values)-1]
		profile.MedianPrice, profile.PriceMonth = last.Value, last.Month
	}
	return profile
}

// yearOverYear is the percent change from the point 12 months before the
// last one, rounded to one decimal; nil without that point.
func yearOverYear(points []Point) *float64 {
	last := points[len(points)-1]
	target := last.Month.AddDate(-1, 0, 0)
	for i := len(points) - 1; i >= 0; i-- {
		if points[i].Month.Equal(target) && points[i].Value > 0 {
			change := math.Round((last.Value/points[i].Value-1)*1000) / 10
			return &change
		}
	}
	return nil
}

// H T T P ----------------------------------------- //

// ProfileHandler owns GET /api/v1/markets and /api/v1/markets/{code}.
type ProfileHandler struct{ profiles *ProfileService }

// NewProfileHandler returns a handler backed by profiles.
func NewProfileHandler(profiles *ProfileService) *ProfileHandler {
	return &ProfileHandler{profiles: profiles}
}

type sourceView struct {
	Name    string   `json:"name"`
	URL     string   `json:"url,omitempty"`
	Metrics []string `json:"metrics"`
}

type profileView struct {
	Code            Code         `json:"code"`
	Name            string       `json:"name"`
	Plain           string       `json:"plain"`
	MedianPrice     *int         `json:"median_price"`
	PriceMonth      string       `json:"price_month,omitempty"` // "2026-09"
	MedianRent      *int         `json:"median_rent"`
	RentMonth       string       `json:"rent_month,omitempty"`
	RentGrowth1y    *float64     `json:"rent_growth_1y"`
	PropertyTaxRate *float64     `json:"property_tax_rate"`
	CrimePer1000    *float64     `json:"crime_per_1000"`
	Sources         []sourceView `json:"sources"`
}

func toProfileView(profile Profile) profileView {
	view := profileView{
		Code:            profile.Market.Code,
		Name:            profile.Market.Name,
		Plain:           profile.Text.Plain,
		RentGrowth1y:    profile.RentGrowth1y,
		PropertyTaxRate: profile.Text.PropertyTaxRate,
		CrimePer1000:    profile.Text.CrimePer1000,
		Sources:         []sourceView{},
	}
	if profile.MedianPrice > 0 {
		price := int(math.Round(profile.MedianPrice))
		view.MedianPrice, view.PriceMonth = &price, profile.PriceMonth.Format("2006-01")
		view.Sources = append(view.Sources, sourceView{"Zillow Home Value Index", "https://www.zillow.com/research/data/", []string{"median_price"}})
	}
	if profile.MedianRent > 0 {
		rent := int(math.Round(profile.MedianRent))
		view.MedianRent, view.RentMonth = &rent, profile.RentMonth.Format("2006-01")
		view.Sources = append(view.Sources, sourceView{"Zillow Observed Rent Index", "https://www.zillow.com/research/data/", []string{"median_rent", "rent_growth_1y"}})
	}
	if profile.Text.PropertyTaxSource != "" {
		view.Sources = append(view.Sources, sourceView{Name: profile.Text.PropertyTaxSource, Metrics: []string{"property_tax_rate"}})
	}
	if profile.Text.CrimeSource != "" {
		view.Sources = append(view.Sources, sourceView{Name: profile.Text.CrimeSource, Metrics: []string{"crime_per_1000"}})
	}
	return view
}

// List handles GET /api/v1/markets. Public.
func (handler *ProfileHandler) List(w http.ResponseWriter, r *http.Request) {
	profiles := handler.profiles.Profiles(r.Context())
	views := make([]profileView, 0, len(profiles))
	for _, profile := range profiles {
		views = append(views, toProfileView(profile))
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "public, max-age=3600")
	_ = json.NewEncoder(w).Encode(map[string]any{"markets": views})
}

// Get handles GET /api/v1/markets/{code}. Public.
func (handler *ProfileHandler) Get(w http.ResponseWriter, r *http.Request) {
	market, err := ParseCode(r.PathValue("code"))
	if err == nil {
		var profile Profile
		profile, err = handler.profiles.Profile(r.Context(), market.Code)
		if err == nil {
			w.Header().Set("Content-Type", "application/json")
			w.Header().Set("Cache-Control", "public, max-age=3600")
			_ = json.NewEncoder(w).Encode(map[string]any{"market": toProfileView(profile)})
			return
		}
	}
	if errors.Is(err, ErrUnknownMarket) {
		writeMarketError(w, http.StatusNotFound, "unknown market")
		return
	}
	writeMarketError(w, http.StatusInternalServerError, "could not load market")
}
