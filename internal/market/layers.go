package market

import (
	"bufio"
	"bytes"
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"net/http"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

// The map's info views: rent growth and median home value painted over the
// map's search area as a LayerGrid × LayerGrid field. Values come from
// Zillow's zip-code files; each cell blends the zips nearest to it, placed by
// the Census Bureau's zip (ZCTA) internal points.

const (
	// LayerGrid and LayerAreaMeters match the web map: a 9 × 9 field over
	// the 9 km square its pins are laid across.
	LayerGrid       = 9
	LayerAreaMeters = 9000.0

	// layerReach is how far from the market center a zip may be to count;
	// a little past the corners, so edge cells blend with their neighbors.
	layerReach = 15000.0
	// layerNeighbors is how many nearest zips one cell blends.
	layerNeighbors = 4

	layerRefresh    = 12 * time.Hour
	layerRetryAfter = 15 * time.Minute

	metersPerDegreeLat     = 110540.0
	metersPerDegreeLonAtEq = 111320.0
)

// ZipPoint is a zip code's Census internal point.
type ZipPoint struct {
	Zip       string
	Latitude  float64
	Longitude float64
}

//go:embed zip_centroids.csv
var zipCentroidsCSV []byte

// DefaultZipPoints is the checked-in zip_centroids.csv: every zip within
// 20 km of a market's map center, from the Census 2025 Gazetteer.
func DefaultZipPoints() ([]ZipPoint, error) {
	var points []ZipPoint
	scanner := bufio.NewScanner(bytes.NewReader(zipCentroidsCSV))
	line := 0
	for scanner.Scan() {
		line++
		text := strings.TrimSpace(scanner.Text())
		if text == "" || strings.HasPrefix(text, "#") || strings.HasPrefix(text, "zip,") {
			continue
		}
		fields := strings.Split(text, ",")
		if len(fields) != 3 || len(fields[0]) != 5 {
			return nil, fmt.Errorf("zip_centroids.csv line %d: want zip,latitude,longitude", line)
		}
		lat, errLat := strconv.ParseFloat(fields[1], 64)
		lon, errLon := strconv.ParseFloat(fields[2], 64)
		if errLat != nil || errLon != nil {
			return nil, fmt.Errorf("zip_centroids.csv line %d: bad coordinates", line)
		}
		points = append(points, ZipPoint{Zip: fields[0], Latitude: lat, Longitude: lon})
	}
	return points, scanner.Err()
}

// LayerKind says how a layer's numbers read.
type LayerKind string

const (
	LayerPercent LayerKind = "percent" // e.g. 3.1 means +3.1%
	LayerDollars LayerKind = "dollars"
)

// Layer is one info view over a market's map area.
type Layer struct {
	ID        string
	Label     string
	Kind      LayerKind
	Values    [][]float64 // LayerGrid rows (north first) × LayerGrid cols (west first), 0..1
	Low, High float64     // the real numbers 0 and 1 stand for
	Source    string
	SourceURL string
	AsOf      time.Time // newest month any contributing zip has
	Zips      int       // how many zips fed the field
}

// layerDef is how one layer reads a zip's series.
type layerDef struct {
	id, label, source string
	kind              LayerKind
	value             func(series []Point) (float64, bool)
	from              func(snapshot layerData) map[string][]Point
}

var layerDefs = []layerDef{
	{
		id: "rent-growth", label: "Rent growth", kind: LayerPercent,
		source: "Zillow Observed Rent Index, by zip, 1-year change",
		value: func(series []Point) (float64, bool) {
			if len(series) == 0 {
				return 0, false
			}
			change := yearOverYear(series)
			if change == nil {
				return 0, false
			}
			return *change, true
		},
		from: func(snapshot layerData) map[string][]Point { return snapshot.rents },
	},
	{
		id: "price", label: "Median price", kind: LayerDollars,
		source: "Zillow Home Value Index, by zip",
		value: func(series []Point) (float64, bool) {
			if len(series) == 0 || series[len(series)-1].Value <= 0 {
				return 0, false
			}
			return series[len(series)-1].Value, true
		},
		from: func(snapshot layerData) map[string][]Point { return snapshot.values },
	},
}

type layerData struct {
	rents  map[string][]Point
	values map[string][]Point
	index  map[string]layerIndex
}

// LayerService keeps the zip files in memory, refreshed in the background
// so a map request never waits on a 124 MB download.
type LayerService struct {
	zips   []ZipPoint
	rents  RentSource
	values RentSource

	flood      FloodSource
	floodCache *floodCache
	crime      *crimeStore

	mu   sync.RWMutex
	data layerData
}

// NewLayerService returns a service over zips, reading rents (ZORI by zip)
// and values (ZHVI by zip).
func NewLayerService(zips []ZipPoint, rents, values RentSource) *LayerService {
	return &LayerService{zips: zips, rents: rents, values: values}
}

// ZipFilter accepts exactly the zips in zips, for the zip-file sources.
func ZipFilter(zips []ZipPoint) func(string) bool {
	set := make(map[string]bool, len(zips))
	for _, zip := range zips {
		set[zip.Zip] = true
	}
	return func(region string) bool { return set[region] }
}

// Run refreshes both files now and every layerRefresh until ctx ends. A
// failed download keeps the last good copy and is retried sooner.
func (service *LayerService) Run(ctx context.Context) {
	for {
		wait := layerRefresh
		if err := service.refresh(ctx); err != nil {
			slog.Error("Refresh map layers", "error", err)
			wait = layerRetryAfter
		}
		select {
		case <-ctx.Done():
			return
		case <-time.After(wait):
		}
	}
}

func (service *LayerService) refresh(ctx context.Context) error {
	rents, rentErr := service.rents.MetroRents(ctx)
	values, valueErr := service.values.MetroRents(ctx)
	service.mu.Lock()
	if rentErr == nil {
		service.data.rents = rents
	}
	if valueErr == nil {
		service.data.values = values
	}
	service.data.index = buildIndexes(service.zips, service.data)
	service.mu.Unlock()
	return errors.Join(rentErr, valueErr)
}

// Layers returns market's info views. A layer with fewer than two zips of
// data near the market (or before the first download lands) is left out.
func (service *LayerService) Layers(market Market) []Layer {
	service.mu.RLock()
	snapshot := service.data
	service.mu.RUnlock()

	layers := []Layer{}
	for _, def := range layerDefs {
		if layer, ok := buildLayer(def, def.from(snapshot), service.zips, market); ok {
			layers = append(layers, layer)
		}
	}
	return layers
}

type zipValue struct {
	x, y  float64 // meters east / south of the area's north-west corner
	value float64
}

func buildLayer(def layerDef, series map[string][]Point, zips []ZipPoint, market Market) (Layer, bool) {
	metersPerDegreeLon := metersPerDegreeLonAtEq * math.Cos(market.Latitude*math.Pi/180)
	var known []zipValue
	var asOf time.Time
	for _, zip := range zips {
		x := (zip.Longitude-market.Longitude)*metersPerDegreeLon + LayerAreaMeters/2
		y := (market.Latitude-zip.Latitude)*metersPerDegreeLat + LayerAreaMeters/2
		dx, dy := x-LayerAreaMeters/2, y-LayerAreaMeters/2
		if dx*dx+dy*dy > layerReach*layerReach {
			continue
		}
		points := series[zip.Zip]
		value, ok := def.value(points)
		if !ok {
			continue
		}
		known = append(known, zipValue{x: x, y: y, value: value})
		if last := points[len(points)-1].Month; last.After(asOf) {
			asOf = last
		}
	}
	if len(known) < 2 {
		return Layer{}, false
	}

	cell := LayerAreaMeters / LayerGrid
	raw := make([][]float64, LayerGrid)
	low, high := math.Inf(1), math.Inf(-1)
	for r := range raw {
		raw[r] = make([]float64, LayerGrid)
		for c := range raw[r] {
			v := blend(known, (float64(c)+0.5)*cell, (float64(r)+0.5)*cell)
			raw[r][c] = v
			low, high = math.Min(low, v), math.Max(high, v)
		}
	}
	values := make([][]float64, LayerGrid)
	for r := range raw {
		values[r] = make([]float64, LayerGrid)
		for c, v := range raw[r] {
			if high > low {
				values[r][c] = math.Round((v-low)/(high-low)*100) / 100
			} else {
				values[r][c] = 0.5
			}
		}
	}
	return Layer{
		ID: def.id, Label: def.label, Kind: def.kind, Values: values,
		Low: low, High: high, Source: def.source, SourceURL: "https://www.zillow.com/research/data/",
		AsOf: asOf, Zips: len(known),
	}, true
}

// blend is inverse-distance weighting over the layerNeighbors nearest zips:
// smooth between zips, and exactly a zip's value on top of it.
func blend(known []zipValue, x, y float64) float64 {
	type near struct{ d2, value float64 }
	nearest := make([]near, 0, len(known))
	for _, k := range known {
		dx, dy := k.x-x, k.y-y
		nearest = append(nearest, near{dx*dx + dy*dy, k.value})
	}
	sort.Slice(nearest, func(i, j int) bool { return nearest[i].d2 < nearest[j].d2 })
	if len(nearest) > layerNeighbors {
		nearest = nearest[:layerNeighbors]
	}
	if nearest[0].d2 < 1 {
		return nearest[0].value
	}
	var sum, weights float64
	for _, n := range nearest {
		w := 1 / n.d2
		sum += w * n.value
		weights += w
	}
	return sum / weights
}

// H T T P ----------------------------------------- //

// LayerHandler owns GET /api/v1/markets/{code}/layers.
type LayerHandler struct{ layers *LayerService }

// NewLayerHandler returns a handler backed by layers.
func NewLayerHandler(layers *LayerService) *LayerHandler { return &LayerHandler{layers: layers} }

type layerView struct {
	ID        string      `json:"id"`
	Label     string      `json:"label"`
	Kind      LayerKind   `json:"kind"`
	Low       float64     `json:"low"`
	High      float64     `json:"high"`
	Values    [][]float64 `json:"values"`
	Source    string      `json:"source"`
	SourceURL string      `json:"source_url"`
	AsOf      string      `json:"as_of"` // "2026-09"
	Zips      int         `json:"zips"`
}

// Layers handles GET /api/v1/markets/{code}/layers. Public, always 200 for
// a known market; layers is empty until the data is in.
func (handler *LayerHandler) Layers(w http.ResponseWriter, r *http.Request) {
	market, err := ParseCode(r.PathValue("code"))
	if err != nil {
		writeMarketError(w, http.StatusNotFound, "unknown market")
		return
	}
	layers := handler.layers.Layers(market)
	views := make([]layerView, 0, len(layers))
	for _, layer := range layers {
		views = append(views, layerView{
			ID: layer.ID, Label: layer.Label, Kind: layer.Kind,
			Low: math.Round(layer.Low*10) / 10, High: math.Round(layer.High*10) / 10,
			Values: layer.Values, Source: layer.Source, SourceURL: layer.SourceURL,
			AsOf: layer.AsOf.Format("2006-01"), Zips: layer.Zips,
		})
	}
	w.Header().Set("Content-Type", "application/json")
	if len(views) > 0 {
		w.Header().Set("Cache-Control", "public, max-age=3600")
	} else {
		w.Header().Set("Cache-Control", "no-store")
	}
	_ = json.NewEncoder(w).Encode(map[string]any{
		"market":      market.Code,
		"center":      map[string]float64{"latitude": market.Latitude, "longitude": market.Longitude},
		"area_meters": LayerAreaMeters,
		"grid":        LayerGrid,
		"layers":      views,
	})
}
