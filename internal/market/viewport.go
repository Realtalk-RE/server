package market

import (
	"context"
	"encoding/json"
	"math"
	"net/http"
	"sort"
	"strconv"
	"time"
)

const (
	ViewportMinSpan     = 1000.0
	ViewportMaxSpan     = 200000.0
	ViewportDefaultGrid = 32
	ViewportMinGrid     = 8
	ViewportMaxGrid     = 64

	rangeLowQuantile  = 0.02
	rangeHighQuantile = 0.98
	localLowQuantile  = 0.05
	localHighQuantile = 0.95
	localRangeRadius  = 100000.0
	localRangeMinZips = 20
	viewportReach     = 25000.0
	viewportNeighbors = 4
	zillowResearchURL = "https://www.zillow.com/research/data/"
	floodWait         = 8 * time.Second
)

type layerPoint struct {
	latitude, longitude, value float64
}

type layerIndex struct {
	points    []layerPoint
	low, high float64
	asOf      time.Time
}

func buildIndexes(zips []ZipPoint, data layerData) map[string]layerIndex {
	indexes := map[string]layerIndex{}
	for _, def := range layerDefs {
		if index, ok := buildIndex(def, def.from(data), zips); ok {
			indexes[def.id] = index
		}
	}
	return indexes
}

func buildIndex(def layerDef, series map[string][]Point, zips []ZipPoint) (layerIndex, bool) {
	var points []layerPoint
	var asOf time.Time
	for _, zip := range zips {
		zipSeries := series[zip.Zip]
		value, ok := def.value(zipSeries)
		if !ok {
			continue
		}
		points = append(points, layerPoint{latitude: zip.Latitude, longitude: zip.Longitude, value: value})
		if last := zipSeries[len(zipSeries)-1].Month; last.After(asOf) {
			asOf = last
		}
	}
	if len(points) < 2 {
		return layerIndex{}, false
	}
	values := make([]float64, len(points))
	for i, point := range points {
		values[i] = point.value
	}
	sort.Float64s(values)
	low, high := quantile(values, rangeLowQuantile), quantile(values, rangeHighQuantile)
	if high <= low {
		high = low + 1
	}
	return layerIndex{points: points, low: low, high: high, asOf: asOf}, true
}

func quantile(sorted []float64, q float64) float64 {
	position := q * float64(len(sorted)-1)
	lower, upper := int(math.Floor(position)), int(math.Ceil(position))
	fraction := position - float64(lower)
	return sorted[lower]*(1-fraction) + sorted[upper]*fraction
}

func (service *LayerService) LayersIn(latitude, longitude, spanMeters float64, grid int) []Layer {
	service.mu.RLock()
	indexes := service.data.index
	service.mu.RUnlock()

	layers := []Layer{}
	for _, def := range layerDefs {
		index, ok := indexes[def.id]
		if !ok {
			continue
		}
		if layer, ok := fieldAround(def, index, latitude, longitude, spanMeters, grid); ok {
			layers = append(layers, layer)
		}
	}
	return layers
}

func fieldAround(def layerDef, index layerIndex, latitude, longitude, span float64, grid int) (Layer, bool) {
	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	reach := span*math.Sqrt2/2 + viewportReach
	var known []zipValue
	for _, point := range index.points {
		dx := (point.longitude - longitude) * perDegreeLon
		dy := (latitude - point.latitude) * metersPerDegreeLat
		if dx*dx+dy*dy > reach*reach {
			continue
		}
		known = append(known, zipValue{x: dx + span/2, y: dy + span/2, value: point.value})
	}
	if len(known) < 2 {
		return Layer{}, false
	}

	low, high := index.low, index.high
	if localLow, localHigh, ok := localRange(index.points, latitude, longitude); ok {
		low, high = localLow, localHigh
	}
	cell := span / float64(grid)
	scale := high - low
	values := make([][]float64, grid)
	for r := range values {
		values[r] = make([]float64, grid)
		for c := range values[r] {
			blended := nearestBlend(known, (float64(c)+0.5)*cell, (float64(r)+0.5)*cell)
			values[r][c] = math.Round(math.Min(1, math.Max(0, (blended-low)/scale))*100) / 100
		}
	}
	return Layer{
		ID: def.id, Label: def.label, Kind: def.kind, Values: values,
		Low: low, High: high, Source: def.source, SourceURL: zillowResearchURL,
		AsOf: index.asOf, Zips: len(known),
	}, true
}

func localRange(points []layerPoint, latitude, longitude float64) (float64, float64, bool) {
	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	var values []float64
	for _, point := range points {
		dx := (point.longitude - longitude) * perDegreeLon
		dy := (latitude - point.latitude) * metersPerDegreeLat
		if dx*dx+dy*dy <= localRangeRadius*localRangeRadius {
			values = append(values, point.value)
		}
	}
	if len(values) < localRangeMinZips {
		return 0, 0, false
	}
	sort.Float64s(values)
	low, high := quantile(values, localLowQuantile), quantile(values, localHighQuantile)
	if high <= low {
		return 0, 0, false
	}
	return low, high, true
}

type nearPoint struct{ d2, value float64 }

func nearestBlend(known []zipValue, x, y float64) float64 {
	var best [viewportNeighbors]nearPoint
	filled := 0
	for _, candidate := range known {
		dx, dy := candidate.x-x, candidate.y-y
		d2 := dx*dx + dy*dy
		if d2 < 1 {
			return candidate.value
		}
		if filled < viewportNeighbors {
			best[filled] = nearPoint{d2: d2, value: candidate.value}
			filled++
			continue
		}
		worst := 0
		for i := 1; i < filled; i++ {
			if best[i].d2 > best[worst].d2 {
				worst = i
			}
		}
		if d2 < best[worst].d2 {
			best[worst] = nearPoint{d2: d2, value: candidate.value}
		}
	}
	var sum, weights float64
	for i := 0; i < filled; i++ {
		weight := 1 / best[i].d2
		sum += weight * best[i].value
		weights += weight
	}
	return sum / weights
}

func parseBounded(raw string, low, high float64) (float64, bool) {
	value, err := strconv.ParseFloat(raw, 64)
	if err != nil || math.IsNaN(value) || value < low || value > high {
		return 0, false
	}
	return value, true
}

func (handler *LayerHandler) Viewport(w http.ResponseWriter, r *http.Request) {
	query := r.URL.Query()
	latitude, okLatitude := parseBounded(query.Get("lat"), -90, 90)
	longitude, okLongitude := parseBounded(query.Get("lon"), -180, 180)
	span, okSpan := parseBounded(query.Get("span"), ViewportMinSpan, ViewportMaxSpan)
	grid := ViewportDefaultGrid
	if raw := query.Get("grid"); raw != "" {
		parsed, err := strconv.Atoi(raw)
		if err != nil || parsed < ViewportMinGrid || parsed > ViewportMaxGrid {
			writeMarketError(w, http.StatusBadRequest, "grid must be between 8 and 64")
			return
		}
		grid = parsed
	}
	if !okLatitude || !okLongitude || !okSpan {
		writeMarketError(w, http.StatusBadRequest, "lat, lon and span (meters, 1000 to 200000) are required")
		return
	}

	layers := handler.layers.LayersIn(latitude, longitude, span, grid)
	floodContext, cancel := context.WithTimeout(r.Context(), floodWait)
	defer cancel()
	if flood, ok := handler.layers.FloodLayer(floodContext, latitude, longitude, span, grid); ok {
		layers = append(layers, flood)
	}
	if schools, ok := handler.layers.SchoolLayer(latitude, longitude, span, grid); ok {
		layers = append(layers, schools)
	}
	crimeContext, cancelCrime := context.WithTimeout(r.Context(), crimeWait)
	defer cancelCrime()
	crime, hasCrime, crimeComplete := handler.layers.CrimeLayer(crimeContext, latitude, longitude, span, grid)
	if hasCrime {
		layers = append(layers, crime)
	}
	views := make([]layerView, 0, len(layers))
	for _, layer := range layers {
		asOf := ""
		if !layer.AsOf.IsZero() {
			asOf = layer.AsOf.Format("2006-01")
		}
		views = append(views, layerView{
			ID: layer.ID, Label: layer.Label, Kind: layer.Kind,
			Low: math.Round(layer.Low*10) / 10, High: math.Round(layer.High*10) / 10,
			Values: layer.Values, Source: layer.Source, SourceURL: layer.SourceURL,
			AsOf: asOf, Zips: layer.Zips,
		})
	}
	w.Header().Set("Content-Type", "application/json")
	if len(views) > 0 && crimeComplete {
		w.Header().Set("Cache-Control", "public, max-age=3600")
	} else {
		w.Header().Set("Cache-Control", "no-store")
	}
	_ = json.NewEncoder(w).Encode(map[string]any{
		"center":      map[string]float64{"latitude": latitude, "longitude": longitude},
		"span_meters": span,
		"grid":        grid,
		"layers":      views,
	})
}
