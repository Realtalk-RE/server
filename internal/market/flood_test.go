package market

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
)

type floodFake struct {
	server *httptest.Server
	calls  atomic.Int32
}

func newFloodFake(t *testing.T, status int, body string) *floodFake {
	t.Helper()
	fake := &floodFake{}
	fake.server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		fake.calls.Add(1)
		w.WriteHeader(status)
		_, _ = fmt.Fprint(w, body)
	}))
	t.Cleanup(fake.server.Close)
	return fake
}

func rectangle(west, south, east, north float64) string {
	return fmt.Sprintf("[[[%f,%f],[%f,%f],[%f,%f],[%f,%f],[%f,%f]]]", west, south, east, south, east, north, west, north, west, south)
}

func floodBody(center Market) string {
	return fmt.Sprintf(`{"features":[
		{"attributes":{"FLD_ZONE":"AE","SFHA_TF":"T","ZONE_SUBTY":""},"geometry":{"rings":%s}},
		{"attributes":{"FLD_ZONE":"X","SFHA_TF":"F","ZONE_SUBTY":"0.2 PCT ANNUAL CHANCE FLOOD HAZARD"},"geometry":{"rings":%s}},
		{"attributes":{"FLD_ZONE":"X","SFHA_TF":"F","ZONE_SUBTY":"AREA OF MINIMAL FLOOD HAZARD"},"geometry":{"rings":%s}}
	]}`,
		rectangle(center.Longitude, center.Latitude-1, center.Longitude+1, center.Latitude+1),
		rectangle(center.Longitude-1, center.Latitude-1, center.Longitude, center.Latitude-0.02),
		rectangle(center.Longitude-1, center.Latitude+0.02, center.Longitude, center.Latitude+1),
	)
}

func TestFloodRiskReadsFemaZones(t *testing.T) {
	cases := map[string]struct {
		special, subtype string
		want             float64
	}{
		"special flood hazard area": {"T", "", 1},
		"floodway":                  {"T", "FLOODWAY", 1},
		"0.2 percent chance":        {"F", "0.2 PCT ANNUAL CHANCE FLOOD HAZARD", 0.2},
		"reduced risk by levee":     {"F", "AREA WITH REDUCED FLOOD RISK DUE TO LEVEE", 0.2},
		"shallow":                   {"F", "1 PCT DEPTH LESS THAN 1 FOOT", 0.25},
		"minimal":                   {"F", "AREA OF MINIMAL FLOOD HAZARD", 0},
	}
	for name, c := range cases {
		if got := floodRisk(c.special, c.subtype); got != c.want {
			t.Fatalf("%s: risk %v, want %v", name, got, c.want)
		}
	}
}

func TestFloodLayerScoresEachCellByItsZone(t *testing.T) {
	center := Markets["PHX"]
	fake := newFloodFake(t, http.StatusOK, floodBody(center))
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithFlood(NewFEMAFloodSource(fake.server.URL))

	layer, ok := service.FloodLayer(context.Background(), center.Latitude, center.Longitude, 10000, 8)
	if !ok {
		t.Fatal("expected a flood layer")
	}
	if layer.ID != "flood" || layer.Kind != LayerRisk || layer.Low != 0 || layer.High != 1 || !layer.AsOf.IsZero() {
		t.Fatalf("layer = %+v", layer)
	}
	if len(layer.Values) != 8 || len(layer.Values[0]) != 8 {
		t.Fatalf("grid %d × %d", len(layer.Values), len(layer.Values[0]))
	}
	for r := range layer.Values {
		if layer.Values[r][7] != 1 {
			t.Fatalf("row %d east edge = %v, want 1 (inside the flood hazard area)", r, layer.Values[r][7])
		}
	}
	if layer.Values[7][0] != 0.2 {
		t.Fatalf("south-west cell = %v, want 0.2 (0.2 percent chance zone)", layer.Values[7][0])
	}
	if layer.Values[0][0] != 0 {
		t.Fatalf("north-west cell = %v, want 0 (minimal hazard)", layer.Values[0][0])
	}
}

func TestFloodLayerIsCachedPerView(t *testing.T) {
	center := Markets["PHX"]
	fake := newFloodFake(t, http.StatusOK, floodBody(center))
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithFlood(NewFEMAFloodSource(fake.server.URL))

	for i := 0; i < 3; i++ {
		if _, ok := service.FloodLayer(context.Background(), center.Latitude, center.Longitude, 10000, 8); !ok {
			t.Fatal("expected a flood layer")
		}
	}
	if fake.calls.Load() != 1 {
		t.Fatalf("FEMA was asked %d times, want 1", fake.calls.Load())
	}
}

func TestFloodLayerIsLeftOutWhenFemaFails(t *testing.T) {
	center := Markets["PHX"]
	fake := newFloodFake(t, http.StatusInternalServerError, "")
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithFlood(NewFEMAFloodSource(fake.server.URL))
	if _, ok := service.FloodLayer(context.Background(), center.Latitude, center.Longitude, 10000, 8); ok {
		t.Fatal("a failed FEMA request should leave the layer out")
	}
}

func TestFloodLayerNeedsAZoomedInView(t *testing.T) {
	center := Markets["PHX"]
	fake := newFloodFake(t, http.StatusOK, floodBody(center))
	service := NewLayerService(nil, zipSource{}, zipSource{}).WithFlood(NewFEMAFloodSource(fake.server.URL))
	if _, ok := service.FloodLayer(context.Background(), center.Latitude, center.Longitude, FloodMaxSpan+1, 8); ok {
		t.Fatal("a view wider than the limit should not ask FEMA")
	}
	if fake.calls.Load() != 0 {
		t.Fatalf("FEMA was asked %d times for a view that is too wide", fake.calls.Load())
	}
}

func TestViewportRouteIncludesFloodRisk(t *testing.T) {
	center := Markets["PHX"]
	fake := newFloodFake(t, http.StatusOK, floodBody(center))
	service := viewportService(t).WithFlood(NewFEMAFloodSource(fake.server.URL))
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/v1/map/layers", NewLayerHandler(service).Viewport)

	response := httptest.NewRecorder()
	mux.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/api/v1/map/layers?lat=33.4152&lon=-111.8315&span=10000&grid=8", nil))
	var body struct {
		Layers []layerView `json:"layers"`
	}
	if err := json.NewDecoder(response.Body).Decode(&body); err != nil {
		t.Fatal(err)
	}
	var flood *layerView
	for i := range body.Layers {
		if body.Layers[i].ID == "flood" {
			flood = &body.Layers[i]
		}
	}
	if flood == nil || flood.Kind != LayerRisk || flood.AsOf != "" {
		t.Fatalf("layers = %+v", body.Layers)
	}

	wide := httptest.NewRecorder()
	mux.ServeHTTP(wide, httptest.NewRequest(http.MethodGet, "/api/v1/map/layers?lat=33.4152&lon=-111.8315&span=90000&grid=8", nil))
	var wideBody struct {
		Layers []layerView `json:"layers"`
	}
	_ = json.NewDecoder(wide.Body).Decode(&wideBody)
	for _, layer := range wideBody.Layers {
		if layer.ID == "flood" {
			t.Fatal("flood risk should be left out of a wide view")
		}
	}
}
