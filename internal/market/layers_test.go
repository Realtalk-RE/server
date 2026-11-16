package market

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

// A zip file has four more columns than a metro file before the months.
const sampleZipCSV = `RegionID,SizeRank,RegionName,RegionType,StateName,State,City,Metro,CountyName,2025-08-31,2025-09-30,2026-08-31,2026-09-30
1,1,85201,zip,AZ,AZ,Mesa,"Phoenix-Mesa-Chandler, AZ",Maricopa County,1900,2000,2050,2100
2,2,85203,zip,AZ,AZ,Mesa,"Phoenix-Mesa-Chandler, AZ",Maricopa County,,1800,1850,1854
3,3,10001,zip,NY,NY,New York,"New York-Newark-Jersey City, NY-NJ-PA",New York County,3000,3100,3200,3300
`

func TestParseWideReadsZipFilesAndFilters(t *testing.T) {
	keep := func(zip string) bool { return zip != "10001" }
	series, err := parseWide(strings.NewReader(sampleZipCSV), keep, 3)
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := series["10001"]; ok {
		t.Fatal("a zip outside the filter was kept")
	}
	mesa := series["85201"]
	if len(mesa) != 3 || !mesa[0].Month.Equal(month(2025, 9)) || mesa[2].Value != 2100 {
		t.Fatalf("85201 = %+v, want the last 3 months", mesa)
	}
	if growth := yearOverYear(mesa); growth == nil || *growth != 5 {
		t.Fatalf("growth = %v, want 5", growth)
	}
	if growth := yearOverYear(series["85203"]); growth == nil || *growth != 3 {
		t.Fatalf("85203 growth = %v, want 3", growth)
	}
}

func TestDefaultZipPointsLoad(t *testing.T) {
	points, err := DefaultZipPoints()
	if err != nil {
		t.Fatal(err)
	}
	if len(points) < 100 {
		t.Fatalf("only %d zip points", len(points))
	}
	// Every market has zips around its map.
	for _, code := range []Code{"PHX", "AUS", "DFW", "IND", "LAS"} {
		market := Markets[code]
		near := 0
		for _, p := range points {
			dy := (p.Latitude - market.Latitude) * metersPerDegreeLat
			dx := (p.Longitude - market.Longitude) * metersPerDegreeLonAtEq
			if dx*dx+dy*dy < layerReach*layerReach*2 {
				near++
			}
		}
		if near < 2 {
			t.Errorf("%s has %d zips near its map", code, near)
		}
	}
}

func TestBuildLayerBlendsZipsAcrossTheGrid(t *testing.T) {
	center := Markets["PHX"]
	// One zip on the west edge, one on the east edge, at the same latitude.
	west := ZipPoint{Zip: "00001", Latitude: center.Latitude, Longitude: center.Longitude - 0.04}
	east := ZipPoint{Zip: "00002", Latitude: center.Latitude, Longitude: center.Longitude + 0.04}
	far := ZipPoint{Zip: "00003", Latitude: center.Latitude + 1, Longitude: center.Longitude}
	series := map[string][]Point{
		"00001": {{Month: month(2026, 9), Value: 300000}},
		"00002": {{Month: month(2026, 9), Value: 600000}},
		"00003": {{Month: month(2026, 9), Value: 9_000_000}}, // too far to count
	}
	layer, ok := buildLayer(layerDefs[1], series, []ZipPoint{west, east, far}, center)
	if !ok {
		t.Fatal("expected a layer")
	}
	if layer.Zips != 2 || layer.Kind != LayerDollars || !layer.AsOf.Equal(month(2026, 9)) {
		t.Fatalf("layer = %+v", layer)
	}
	if len(layer.Values) != LayerGrid || len(layer.Values[0]) != LayerGrid {
		t.Fatalf("grid is %d × %d", len(layer.Values), len(layer.Values[0]))
	}
	row := layer.Values[LayerGrid/2]
	if row[0] != 0 || row[LayerGrid-1] != 1 {
		t.Fatalf("west edge %v, east edge %v: want the cheaper west at 0, the dearer east at 1", row[0], row[LayerGrid-1])
	}
	for c := 1; c < LayerGrid; c++ {
		if row[c] < row[c-1] {
			t.Fatalf("values should rise west to east: %v", row)
		}
	}
	if layer.Low < 300000 || layer.High > 600000 || layer.Low >= layer.High {
		t.Fatalf("low %v high %v", layer.Low, layer.High)
	}
}

func TestBuildLayerNeedsTwoZips(t *testing.T) {
	center := Markets["PHX"]
	zips := []ZipPoint{{Zip: "00001", Latitude: center.Latitude, Longitude: center.Longitude}}
	series := map[string][]Point{"00001": {{Month: month(2026, 9), Value: 1}}}
	if _, ok := buildLayer(layerDefs[1], series, zips, center); ok {
		t.Fatal("one zip shouldn't make a layer")
	}
}

type zipSource struct {
	series map[string][]Point
	err    error
}

func (source zipSource) MetroRents(context.Context) (map[string][]Point, error) {
	return source.series, source.err
}

func TestLayersRouteAndRefresh(t *testing.T) {
	center := Markets["PHX"]
	zips := []ZipPoint{
		{Zip: "00001", Latitude: center.Latitude, Longitude: center.Longitude - 0.03},
		{Zip: "00002", Latitude: center.Latitude, Longitude: center.Longitude + 0.03},
	}
	rents := zipSource{series: map[string][]Point{
		"00001": {{Month: month(2025, 9), Value: 2000}, {Month: month(2026, 9), Value: 2060}},
		"00002": {{Month: month(2025, 9), Value: 2000}, {Month: month(2026, 9), Value: 1980}},
	}}
	values := zipSource{err: errors.New("download timed out")}
	service := NewLayerService(zips, rents, values)
	handler := NewLayerHandler(service)
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/markets/{code}/layers", handler.Layers)

	get := func(path string) (*httptest.ResponseRecorder, []layerView) {
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, path, nil))
		var body struct {
			Layers []layerView `json:"layers"`
		}
		_ = json.NewDecoder(response.Body).Decode(&body)
		return response, body.Layers
	}

	// Before the first download: answers at once, with nothing.
	response, layers := get("/api/v1/markets/PHX/layers")
	if response.Code != http.StatusOK || len(layers) != 0 || response.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("before data: %d %v %q", response.Code, layers, response.Header().Get("Cache-Control"))
	}

	// One file fails: the other's layer still shows.
	if err := service.refresh(context.Background()); err == nil {
		t.Fatal("refresh should report the failed download")
	}
	_, layers = get("/api/v1/markets/phx/layers")
	if len(layers) != 1 || layers[0].ID != "rent-growth" || layers[0].Low != -1 || layers[0].High != 3 || layers[0].AsOf != "2026-09" {
		t.Fatalf("layers = %+v", layers)
	}

	response, _ = get("/api/v1/markets/NYC/layers")
	if response.Code != http.StatusNotFound {
		t.Fatalf("unknown market status = %d", response.Code)
	}
}

func TestRunStopsWithItsContext(t *testing.T) {
	service := NewLayerService(nil, zipSource{}, zipSource{})
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { service.Run(ctx); close(done) }()
	cancel()
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("Run didn't stop")
	}
}
