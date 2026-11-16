package market

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"math"
	"net/http"
	"net/url"
	"sort"
	"strings"
	"sync"
	"time"
)

const (
	LayerRate LayerKind = "rate"

	crimeBaseURL        = "https://api.usa.gov/crime/fbi/cde"
	crimeSourceURL      = "https://cde.ucr.cjis.gov/"
	crimeRequestTimeout = 20 * time.Second
	crimeWait           = 10 * time.Second
	crimeWorkers        = 8
	crimeMaxAgencies    = 40
	crimeReach          = 20000.0
	crimeMinPopulation  = 1000.0
	crimeMinMonths      = 6
	crimeWindowMonths   = 13
	crimeRatePerPeople  = 100000.0
	crimeLow            = 500.0
	crimeHigh           = 5000.0
	crimeRateTTL        = 7 * 24 * time.Hour
	crimeMissTTL        = 24 * time.Hour
	crimeAgencyTTL      = 7 * 24 * time.Hour
	crimeRetryAfter     = 5 * time.Minute
	crimeBackground     = 2 * time.Minute
)

var crimeStates = []string{
	"AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "DC", "FL", "GA", "HI", "ID", "IL", "IN", "IA", "KS", "KY", "LA",
	"ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ", "NM", "NY", "NC", "ND", "OH", "OK", "OR",
	"PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT", "VA", "WA", "WV", "WI", "WY",
}

type CrimeAgency struct {
	ORI       string
	Name      string
	State     string
	Latitude  float64
	Longitude float64
}

type CrimeSource interface {
	Agencies(ctx context.Context) ([]CrimeAgency, error)
	Rate(ctx context.Context, agency CrimeAgency) (float64, bool, error)
}

type FBICrimeSource struct {
	baseURL    string
	key        string
	httpClient *http.Client
	now        func() time.Time
}

func NewFBICrimeSource(baseURL, key string) *FBICrimeSource {
	if baseURL == "" {
		baseURL = crimeBaseURL
	}
	return &FBICrimeSource{baseURL: baseURL, key: key, httpClient: &http.Client{Timeout: crimeRequestTimeout}, now: time.Now}
}

func (source *FBICrimeSource) get(ctx context.Context, path string, target any) error {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, source.baseURL+path, nil)
	if err != nil {
		return fmt.Errorf("build crime request: %w", err)
	}
	request.Header.Set("X-Api-Key", source.key)
	response, err := source.httpClient.Do(request)
	if err != nil {
		return fmt.Errorf("crime request failed: %w", err)
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return fmt.Errorf("crime request: status %d", response.StatusCode)
	}
	if err := json.NewDecoder(response.Body).Decode(target); err != nil {
		return fmt.Errorf("crime response: %w", err)
	}
	return nil
}

func (source *FBICrimeSource) Agencies(ctx context.Context) ([]CrimeAgency, error) {
	var agencies []CrimeAgency
	var failed []string
	for _, state := range crimeStates {
		var body map[string][]struct {
			ORI       string  `json:"ori"`
			Name      string  `json:"agency_name"`
			State     string  `json:"state_abbr"`
			Latitude  float64 `json:"latitude"`
			Longitude float64 `json:"longitude"`
		}
		if err := source.get(ctx, "/agency/byStateAbbr/"+state, &body); err != nil {
			failed = append(failed, state)
			continue
		}
		for _, list := range body {
			for _, agency := range list {
				if agency.ORI == "" || (agency.Latitude == 0 && agency.Longitude == 0) {
					continue
				}
				agencies = append(agencies, CrimeAgency{
					ORI: agency.ORI, Name: agency.Name, State: agency.State,
					Latitude: agency.Latitude, Longitude: agency.Longitude,
				})
			}
		}
	}
	if len(agencies) == 0 {
		return nil, fmt.Errorf("crime agencies: none loaded (%d states failed)", len(failed))
	}
	if len(failed) > 0 {
		slog.Warn("Crime agencies missing states", "states", strings.Join(failed, ","))
	}
	return agencies, nil
}

type crimeSummary struct {
	Offenses struct {
		Actuals map[string]map[string]*float64 `json:"actuals"`
	} `json:"offenses"`
	Populations struct {
		Population map[string]map[string]*float64 `json:"population"`
	} `json:"populations"`
}

func (source *FBICrimeSource) summary(ctx context.Context, agency CrimeAgency, offense string) (crimeSummary, error) {
	now := source.now()
	from := now.AddDate(0, -(crimeWindowMonths - 1), 0)
	query := url.Values{"from": {from.Format("01-2006")}, "to": {now.Format("01-2006")}}
	var body crimeSummary
	err := source.get(ctx, "/summarized/agency/"+url.PathEscape(agency.ORI)+"/"+offense+"?"+query.Encode(), &body)
	return body, err
}

func (source *FBICrimeSource) Rate(ctx context.Context, agency CrimeAgency) (float64, bool, error) {
	violent, err := source.summary(ctx, agency, "violent-crime")
	if err != nil {
		return 0, false, err
	}
	property, err := source.summary(ctx, agency, "property-crime")
	if err != nil {
		return 0, false, err
	}
	rate, ok := annualRate(agency.Name, violent, property)
	return rate, ok, nil
}

func annualRate(name string, violent, property crimeSummary) (float64, bool) {
	violentMonths := violent.Offenses.Actuals[name+" Offenses"]
	propertyMonths := property.Offenses.Actuals[name+" Offenses"]
	populations := violent.Populations.Population[name]
	var offenses, people float64
	months := 0
	for month, violentCount := range violentMonths {
		propertyCount, population := propertyMonths[month], populations[month]
		if violentCount == nil || propertyCount == nil || population == nil {
			continue
		}
		offenses += *violentCount + *propertyCount
		people += *population
		months++
	}
	if months < crimeMinMonths || people <= 0 {
		return 0, false
	}
	averagePopulation := people / float64(months)
	if averagePopulation < crimeMinPopulation {
		return 0, false
	}
	return offenses / float64(months) * 12 / averagePopulation * crimeRatePerPeople, true
}

type crimeRate struct {
	value float64
	known bool
	at    time.Time
}

type crimeStore struct {
	source CrimeSource
	slots  chan struct{}

	mu       sync.Mutex
	agencies []CrimeAgency
	loadedAt time.Time
	failedAt time.Time
	loading  bool
	rates    map[string]crimeRate
	inflight map[string]chan struct{}
}

func (service *LayerService) WithCrime(source CrimeSource) *LayerService {
	service.crime = &crimeStore{
		source:   source,
		slots:    make(chan struct{}, crimeWorkers),
		rates:    map[string]crimeRate{},
		inflight: map[string]chan struct{}{},
	}
	return service
}

func (service *LayerService) RunCrime(ctx context.Context) {
	store := service.crime
	if store == nil {
		return
	}
	for {
		store.loadAgencies(ctx)
		wait := crimeAgencyTTL
		store.mu.Lock()
		if store.loadedAt.IsZero() {
			wait = crimeRetryAfter
		}
		store.mu.Unlock()
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
	}
}

func (store *crimeStore) loadAgencies(ctx context.Context) {
	store.mu.Lock()
	if store.loading {
		store.mu.Unlock()
		return
	}
	store.loading = true
	store.mu.Unlock()

	agencies, err := store.source.Agencies(ctx)

	store.mu.Lock()
	defer store.mu.Unlock()
	store.loading = false
	if err != nil {
		store.failedAt = time.Now()
		slog.Error("Crime agencies", "error", err)
		return
	}
	store.agencies = agencies
	store.loadedAt = time.Now()
	slog.Info("Crime agencies loaded", "count", len(agencies))
}

type nearAgency struct {
	agency   CrimeAgency
	distance float64
}

func (store *crimeStore) agenciesNear(latitude, longitude, span float64) []nearAgency {
	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	reach := span*math.Sqrt2/2 + crimeReach
	store.mu.Lock()
	defer store.mu.Unlock()
	var near []nearAgency
	for _, agency := range store.agencies {
		dx := (agency.Longitude - longitude) * perDegreeLon
		dy := (latitude - agency.Latitude) * metersPerDegreeLat
		distance := math.Hypot(dx, dy)
		if distance <= reach {
			near = append(near, nearAgency{agency: agency, distance: distance})
		}
	}
	sort.Slice(near, func(i, j int) bool { return near[i].distance < near[j].distance })
	if len(near) > crimeMaxAgencies {
		near = near[:crimeMaxAgencies]
	}
	return near
}

func (store *crimeStore) fresh(ori string) (crimeRate, bool) {
	rate, ok := store.rates[ori]
	if !ok {
		return crimeRate{}, false
	}
	ttl := crimeRateTTL
	if !rate.known {
		ttl = crimeMissTTL
	}
	return rate, time.Since(rate.at) < ttl
}

func (store *crimeStore) fetch(agency CrimeAgency) chan struct{} {
	store.mu.Lock()
	if done, running := store.inflight[agency.ORI]; running {
		store.mu.Unlock()
		return done
	}
	done := make(chan struct{})
	store.inflight[agency.ORI] = done
	store.mu.Unlock()

	go func() {
		store.slots <- struct{}{}
		ctx, cancel := context.WithTimeout(context.Background(), crimeBackground)
		value, known, err := store.source.Rate(ctx, agency)
		cancel()
		<-store.slots
		store.mu.Lock()
		if err != nil {
			slog.Warn("Crime rate", "ori", agency.ORI, "error", err)
		} else {
			store.rates[agency.ORI] = crimeRate{value: value, known: known, at: time.Now()}
		}
		delete(store.inflight, agency.ORI)
		store.mu.Unlock()
		close(done)
	}()
	return done
}

func (service *LayerService) CrimeLayer(ctx context.Context, latitude, longitude, span float64, grid int) (Layer, bool, bool) {
	store := service.crime
	if store == nil {
		return Layer{}, false, true
	}
	near := store.agenciesNear(latitude, longitude, span)
	if len(near) == 0 {
		return Layer{}, false, true
	}

	var pending []chan struct{}
	store.mu.Lock()
	var missing []CrimeAgency
	for _, entry := range near {
		if _, ok := store.fresh(entry.agency.ORI); !ok {
			missing = append(missing, entry.agency)
		}
	}
	store.mu.Unlock()
	for _, agency := range missing {
		pending = append(pending, store.fetch(agency))
	}
	complete := true
	for _, done := range pending {
		select {
		case <-done:
		case <-ctx.Done():
			complete = false
		}
		if !complete {
			break
		}
	}

	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	var known []zipValue
	store.mu.Lock()
	for _, entry := range near {
		rate, ok := store.fresh(entry.agency.ORI)
		if !ok {
			complete = false
			continue
		}
		if !rate.known {
			continue
		}
		dx := (entry.agency.Longitude - longitude) * perDegreeLon
		dy := (latitude - entry.agency.Latitude) * metersPerDegreeLat
		known = append(known, zipValue{x: dx + span/2, y: dy + span/2, value: rate.value})
	}
	store.mu.Unlock()
	if len(known) < 2 {
		return Layer{}, false, complete
	}

	cell := span / float64(grid)
	scale := crimeHigh - crimeLow
	values := make([][]float64, grid)
	for r := range values {
		values[r] = make([]float64, grid)
		for c := range values[r] {
			blended := nearestBlend(known, (float64(c)+0.5)*cell, (float64(r)+0.5)*cell)
			values[r][c] = math.Round(math.Min(1, math.Max(0, (blended-crimeLow)/scale))*100) / 100
		}
	}
	return Layer{
		ID: "crime", Label: "Crime", Kind: LayerRate, Values: values,
		Low: crimeLow, High: crimeHigh,
		Source: "FBI Crime Data Explorer", SourceURL: crimeSourceURL,
		Zips: len(known),
	}, true, complete
}
