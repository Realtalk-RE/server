package market

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"testing"
)

func viewportService(t *testing.T) *LayerService {
	t.Helper()
	center := Markets["PHX"]
	zips := []ZipPoint{
		{Zip: "00001", Latitude: center.Latitude, Longitude: center.Longitude - 0.05},
		{Zip: "00002", Latitude: center.Latitude, Longitude: center.Longitude},
		{Zip: "00003", Latitude: center.Latitude, Longitude: center.Longitude + 0.05},
		{Zip: "00004", Latitude: center.Latitude + 20, Longitude: center.Longitude},
		{Zip: "00005", Latitude: center.Latitude + 20, Longitude: center.Longitude + 0.05},
	}
	rents := zipSource{series: map[string][]Point{
		"00001": {{Month: month(2025, 9), Value: 2000}, {Month: month(2026, 9), Value: 1960}},
		"00002": {{Month: month(2025, 9), Value: 2000}, {Month: month(2026, 9), Value: 2040}},
		"00003": {{Month: month(2025, 9), Value: 2000}, {Month: month(2026, 9), Value: 2120}},
		"00004": {{Month: month(2025, 9), Value: 1000}, {Month: month(2026, 9), Value: 1100}},
		"00005": {{Month: month(2025, 9), Value: 1000}, {Month: month(2026, 9), Value: 1090}},
	}}
	service := NewLayerService(zips, rents, zipSource{err: errors.New("no values")})
	if err := service.refresh(context.Background()); err == nil {
		t.Fatal("refresh should report the missing value file")
	}
	return service
}

func TestLayersInPaintsLiveZipsAroundTheViewport(t *testing.T) {
	service := viewportService(t)
	center := Markets["PHX"]

	layers := service.LayersIn(center.Latitude, center.Longitude, 20000, 16)
	if len(layers) != 1 || layers[0].ID != "rent-growth" {
		t.Fatalf("layers = %+v", layers)
	}
	layer := layers[0]
	if len(layer.Values) != 16 || len(layer.Values[0]) != 16 || layer.Zips != 3 {
		t.Fatalf("grid %d × %d, zips %d", len(layer.Values), len(layer.Values[0]), layer.Zips)
	}
	row := layer.Values[8]
	if !(row[0] < row[15]) {
		t.Fatalf("growth rises west to east, so the field should too: %v", row)
	}
	for _, cell := range row {
		if cell < 0 || cell > 1 {
			t.Fatalf("cell %v outside 0..1", cell)
		}
	}
	if layer.Low >= layer.High || !layer.AsOf.Equal(month(2026, 9)) {
		t.Fatalf("low %v high %v as of %v", layer.Low, layer.High, layer.AsOf)
	}
}

func TestLayersInFallsBackToTheNationalRangeWhereZipsAreSparse(t *testing.T) {
	service := viewportService(t)
	center := Markets["PHX"]

	here := service.LayersIn(center.Latitude, center.Longitude, 20000, 8)
	there := service.LayersIn(center.Latitude+20, center.Longitude, 20000, 8)
	if len(here) != 1 || len(there) != 1 {
		t.Fatalf("here %d layers, there %d", len(here), len(there))
	}
	if here[0].Low != there[0].Low || here[0].High != there[0].High {
		t.Fatalf("range moved: %v–%v vs %v–%v", here[0].Low, here[0].High, there[0].Low, there[0].High)
	}
}

func TestLayersInLeavesOutAreasWithoutZips(t *testing.T) {
	service := viewportService(t)
	if layers := service.LayersIn(-40, 100, 20000, 8); len(layers) != 0 {
		t.Fatalf("an area with no zips returned %+v", layers)
	}
}

func TestViewportRoute(t *testing.T) {
	service := viewportService(t)
	handler := NewLayerHandler(service)
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/map/layers", handler.Viewport)

	get := func(query string) *httptest.ResponseRecorder {
		response := httptest.NewRecorder()
		mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/map/layers?"+query, nil))
		return response
	}

	ok := get("lat=33.4152&lon=-111.8315&span=20000&grid=12")
	if ok.Code != http.StatusOK || ok.Header().Get("Cache-Control") != "public, max-age=3600" {
		t.Fatalf("status %d cache %q", ok.Code, ok.Header().Get("Cache-Control"))
	}
	var body struct {
		Grid   int         `json:"grid"`
		Span   float64     `json:"span_meters"`
		Layers []layerView `json:"layers"`
	}
	if err := json.NewDecoder(ok.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	if body.Grid != 12 || body.Span != 20000 || len(body.Layers) != 2 || body.Layers[0].ID != "rent-growth" || body.Layers[1].ID != "schools" || len(body.Layers[0].Values) != 12 {
		t.Fatalf("body = %+v", body)
	}

	empty := get("lat=-40&lon=100&span=20000")
	if empty.Code != http.StatusOK || empty.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("empty area: %d %q", empty.Code, empty.Header().Get("Cache-Control"))
	}

	for name, query := range map[string]string{
		"no position":     "span=20000",
		"latitude range":  "lat=95&lon=0&span=20000",
		"span too big":    "lat=33&lon=-111&span=900000",
		"span too small":  "lat=33&lon=-111&span=10",
		"grid too small":  "lat=33&lon=-111&span=20000&grid=2",
		"grid not number": "lat=33&lon=-111&span=20000&grid=big",
	} {
		if response := get(query); response.Code != http.StatusBadRequest {
			t.Fatalf("%s: status %d, want 400", name, response.Code)
		}
	}
}

func TestDefaultZipPointsCoverTheCountry(t *testing.T) {
	points, err := DefaultZipPoints()
	if err != nil {
		t.Fatal(err)
	}
	if len(points) < 30000 {
		t.Fatalf("only %d zip points; want every US zip", len(points))
	}
}

func TestLayersInScalesColorsToTheZipsAroundTheView(t *testing.T) {
	center := Markets["PHX"]
	var zips []ZipPoint
	series := map[string][]Point{}
	for i := 0; i < 30; i++ {
		zip := ZipPoint{Zip: fmt.Sprintf("%05d", i), Latitude: center.Latitude, Longitude: center.Longitude + float64(i-15)*0.01}
		zips = append(zips, zip)
		series[zip.Zip] = []Point{{Month: month(2025, 9), Value: 1000}, {Month: month(2026, 9), Value: 1000 + float64(i)}}
	}
	for i := 0; i < 30; i++ {
		zip := ZipPoint{Zip: fmt.Sprintf("9%04d", i), Latitude: center.Latitude + 20, Longitude: center.Longitude + float64(i)*0.01}
		zips = append(zips, zip)
		series[zip.Zip] = []Point{{Month: month(2025, 9), Value: 1000}, {Month: month(2026, 9), Value: 1000 + float64(300+i*10)}}
	}
	service := NewLayerService(zips, zipSource{series: series}, zipSource{err: errors.New("no values")})
	_ = service.refresh(context.Background())

	here := service.LayersIn(center.Latitude, center.Longitude, 20000, 8)
	there := service.LayersIn(center.Latitude+20, center.Longitude, 20000, 8)
	if len(here) != 1 || len(there) != 1 {
		t.Fatalf("here %d layers, there %d", len(here), len(there))
	}
	if here[0].High > 4 || there[0].Low < 25 {
		t.Fatalf("colors should follow the zips nearby: here %v–%v, there %v–%v", here[0].Low, here[0].High, there[0].Low, there[0].High)
	}
}
