package market

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

type crimeFake struct {
	server  *httptest.Server
	summary atomic.Int32
	keys    []string
}

func monthKeys(now time.Time, count int) []string {
	keys := make([]string, 0, count)
	for i := count - 1; i >= 0; i-- {
		keys = append(keys, now.AddDate(0, -i, 0).Format("01-2006"))
	}
	return keys
}

func summaryBody(name string, months []string, perMonth, population int, missing int) string {
	actuals, populations := []string{}, []string{}
	for i, month := range months {
		if i >= len(months)-missing {
			actuals = append(actuals, fmt.Sprintf("%q:null", month))
		} else {
			actuals = append(actuals, fmt.Sprintf("%q:%d", month, perMonth))
		}
		populations = append(populations, fmt.Sprintf("%q:%d", month, population))
	}
	return fmt.Sprintf(`{"offenses":{"actuals":{"%s Offenses":{%s}}},"populations":{"population":{"%s":{%s}}}}`,
		name, strings.Join(actuals, ","), name, strings.Join(populations, ","))
}

func newCrimeFake(t *testing.T, center Market) *crimeFake {
	t.Helper()
	fake := &crimeFake{}
	months := monthKeys(time.Now(), crimeWindowMonths)
	mux := http.NewServeMux()
	mux.HandleFunc("GET /agency/byStateAbbr/{state}", func(w http.ResponseWriter, r *http.Request) {
		fake.keys = append(fake.keys, r.Header.Get("X-Api-Key"))
		if r.PathValue("state") != "AZ" {
			_, _ = fmt.Fprint(w, `{}`)
			return
		}
		_, _ = fmt.Fprintf(w, `{"MARICOPA":[
			{"ori":"AZ0001","agency_name":"West PD","state_abbr":"AZ","latitude":%f,"longitude":%f},
			{"ori":"AZ0002","agency_name":"East PD","state_abbr":"AZ","latitude":%f,"longitude":%f},
			{"ori":"AZ0003","agency_name":"Tiny PD","state_abbr":"AZ","latitude":%f,"longitude":%f},
			{"ori":"AZ0004","agency_name":"Nowhere PD","state_abbr":"AZ","latitude":0,"longitude":0}
		]}`,
			center.Latitude, center.Longitude-0.05,
			center.Latitude, center.Longitude+0.05,
			center.Latitude+0.01, center.Longitude)
	})
	mux.HandleFunc("GET /summarized/agency/{ori}/{offense}", func(w http.ResponseWriter, r *http.Request) {
		fake.summary.Add(1)
		switch r.PathValue("ori") {
		case "AZ0001":
			_, _ = fmt.Fprint(w, summaryBody("West PD", months, 100, 100000, 1))
		case "AZ0002":
			_, _ = fmt.Fprint(w, summaryBody("East PD", months, 400, 100000, 1))
		default:
			_, _ = fmt.Fprint(w, summaryBody("Tiny PD", months, 5, 200, 0))
		}
	})
	fake.server = httptest.NewServer(mux)
	t.Cleanup(fake.server.Close)
	return fake
}

func crimeService(t *testing.T, fake *crimeFake) *LayerService {
	t.Helper()
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithCrime(NewFBICrimeSource(fake.server.URL, "secret-key"))
	service.crime.loadAgencies(context.Background())
	return service
}

func TestAnnualRateAveragesMonthsAndSkipsMissingOnes(t *testing.T) {
	months := monthKeys(time.Now(), crimeWindowMonths)
	parse := func(body string) crimeSummary {
		var summary crimeSummary
		if err := decodeJSON(body, &summary); err != nil {
			t.Fatal(err)
		}
		return summary
	}
	violent := parse(summaryBody("City", months, 100, 100000, 1))
	property := parse(summaryBody("City", months, 300, 100000, 3))
	rate, ok := annualRate("City", violent, property)
	if !ok {
		t.Fatal("expected a rate")
	}
	if rate != 4800 {
		t.Fatalf("rate = %v, want 4800 (400 offenses a month on 100k people)", rate)
	}
	if _, ok := annualRate("Tiny", parse(summaryBody("Tiny", months, 5, 200, 0)), parse(summaryBody("Tiny", months, 5, 200, 0))); ok {
		t.Fatal("an agency under the minimum population should have no rate")
	}
	if _, ok := annualRate("City", parse(summaryBody("City", months, 100, 100000, 12)), property); ok {
		t.Fatal("too few reporting months should have no rate")
	}
}

func TestCrimeLayerBlendsAgencyRatesAndSendsTheKeyInAHeader(t *testing.T) {
	center := Markets["PHX"]
	fake := newCrimeFake(t, center)
	service := crimeService(t, fake)

	layer, ok, complete := service.CrimeLayer(context.Background(), center.Latitude, center.Longitude, 20000, 16)
	if !ok || !complete {
		t.Fatalf("ok %v complete %v", ok, complete)
	}
	if layer.ID != "crime" || layer.Kind != LayerRate || layer.Low != crimeLow || layer.High != crimeHigh || layer.Zips != 2 {
		t.Fatalf("layer = %+v", layer)
	}
	row := layer.Values[8]
	if !(row[0] < row[15]) {
		t.Fatalf("the east agency has the higher rate, so the field should rise west to east: %v", row)
	}
	for _, key := range fake.keys {
		if key != "secret-key" {
			t.Fatalf("agency list sent key %q", key)
		}
	}
}

func TestCrimeRatesAreCachedAcrossViews(t *testing.T) {
	center := Markets["PHX"]
	fake := newCrimeFake(t, center)
	service := crimeService(t, fake)

	for i := 0; i < 3; i++ {
		if _, ok, _ := service.CrimeLayer(context.Background(), center.Latitude, center.Longitude, 20000, 8); !ok {
			t.Fatal("expected a crime layer")
		}
	}
	if got := fake.summary.Load(); got != 6 {
		t.Fatalf("FBI summaries fetched %d times, want 6 (3 agencies, 2 offense types, once each)", got)
	}
}

func TestCrimeLayerIsLeftOutWithoutAgenciesNearby(t *testing.T) {
	center := Markets["PHX"]
	service := crimeService(t, newCrimeFake(t, center))
	if _, ok, _ := service.CrimeLayer(context.Background(), -40, 100, 20000, 8); ok {
		t.Fatal("an area with no agencies returned a layer")
	}
}

func TestCrimeLayerIsLeftOutWhenTheFBIFails(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusForbidden)
	}))
	t.Cleanup(server.Close)
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithCrime(NewFBICrimeSource(server.URL, "key"))
	service.crime.loadAgencies(context.Background())
	if _, ok, _ := service.CrimeLayer(context.Background(), 33, -111, 20000, 8); ok {
		t.Fatal("a failing FBI API should leave the layer out")
	}
}

func TestViewportRouteIncludesCrime(t *testing.T) {
	center := Markets["PHX"]
	service := viewportService(t).WithCrime(NewFBICrimeSource(newCrimeFake(t, center).server.URL, "key"))
	service.crime.loadAgencies(context.Background())
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/map/layers", NewLayerHandler(service).Viewport)

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/map/layers?lat=33.4152&lon=-111.8315&span=20000&grid=8", nil))
	var body struct {
		Layers []layerView `json:"layers"`
	}
	if err := decodeJSON(response.Body.String(), &body); err != nil {
		t.Fatal(err)
	}
	found := false
	for _, layer := range body.Layers {
		if layer.ID == "crime" && layer.Kind == LayerRate && layer.AsOf == "" {
			found = true
		}
	}
	if !found {
		t.Fatalf("layers = %+v", body.Layers)
	}
	if response.Header().Get("Cache-Control") != "public, max-age=3600" {
		t.Fatalf("cache %q", response.Header().Get("Cache-Control"))
	}
}

func decodeJSON(raw string, target any) error {
	return json.NewDecoder(strings.NewReader(raw)).Decode(target)
}
