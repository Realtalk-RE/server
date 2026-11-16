package market

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"math"
	"net/http"
	"net/url"
	"strings"
	"sync"
	"time"
)

const (
	LayerRisk LayerKind = "risk"

	FloodMaxSpan = 40000.0

	femaFloodURL        = "https://hazards.fema.gov/arcgis/rest/services/public/NFHL/MapServer/28/query"
	femaSourceURL       = "https://www.fema.gov/flood-maps/national-flood-hazard-layer"
	femaPageSize        = 2000
	femaMaxPages        = 4
	femaGeneralize      = 0.0004
	floodRequestTimeout = 25 * time.Second
	floodCacheTTL       = 6 * time.Hour
	floodCacheMax       = 256

	floodHigh     = 1.0
	floodModerate = 0.2
	floodShallow  = 0.25
)

type FloodZone struct {
	Rings                    [][][2]float64
	Risk                     float64
	west, south, east, north float64
}

type FloodSource interface {
	Zones(ctx context.Context, west, south, east, north float64) ([]FloodZone, error)
}

type FEMAFloodSource struct {
	baseURL    string
	httpClient *http.Client
}

func NewFEMAFloodSource(baseURL string) *FEMAFloodSource {
	if baseURL == "" {
		baseURL = femaFloodURL
	}
	return &FEMAFloodSource{baseURL: baseURL, httpClient: &http.Client{Timeout: floodRequestTimeout}}
}

type femaPage struct {
	Features []struct {
		Attributes struct {
			Zone    string `json:"FLD_ZONE"`
			Special string `json:"SFHA_TF"`
			Subtype string `json:"ZONE_SUBTY"`
		} `json:"attributes"`
		Geometry struct {
			Rings [][][]float64 `json:"rings"`
		} `json:"geometry"`
	} `json:"features"`
	Exceeded bool `json:"exceededTransferLimit"`
	Error    *struct {
		Message string `json:"message"`
	} `json:"error"`
}

func floodRisk(special, subtype string) float64 {
	subtype = strings.ToUpper(subtype)
	switch {
	case special == "T":
		return floodHigh
	case strings.Contains(subtype, "0.2 PCT"), strings.Contains(subtype, "REDUCED FLOOD RISK DUE TO LEVEE"):
		return floodModerate
	case strings.Contains(subtype, "1 PCT DEPTH LESS THAN 1 FOOT"):
		return floodShallow
	default:
		return 0
	}
}

func (source *FEMAFloodSource) Zones(ctx context.Context, west, south, east, north float64) ([]FloodZone, error) {
	var zones []FloodZone
	for page := 0; page < femaMaxPages; page++ {
		query := url.Values{
			"where":              {"1=1"},
			"geometry":           {fmt.Sprintf("%.5f,%.5f,%.5f,%.5f", west, south, east, north)},
			"geometryType":       {"esriGeometryEnvelope"},
			"inSR":               {"4326"},
			"outSR":              {"4326"},
			"spatialRel":         {"esriSpatialRelIntersects"},
			"outFields":          {"FLD_ZONE,SFHA_TF,ZONE_SUBTY"},
			"returnGeometry":     {"true"},
			"geometryPrecision":  {"4"},
			"maxAllowableOffset": {fmt.Sprint(femaGeneralize)},
			"resultOffset":       {fmt.Sprint(page * femaPageSize)},
			"resultRecordCount":  {fmt.Sprint(femaPageSize)},
			"f":                  {"json"},
		}
		request, err := http.NewRequestWithContext(ctx, http.MethodGet, source.baseURL+"?"+query.Encode(), nil)
		if err != nil {
			return nil, fmt.Errorf("build flood request: %w", err)
		}
		response, err := source.httpClient.Do(request)
		if err != nil {
			return nil, fmt.Errorf("flood zones: %w", err)
		}
		var body femaPage
		err = json.NewDecoder(response.Body).Decode(&body)
		_ = response.Body.Close()
		if response.StatusCode != http.StatusOK || err != nil {
			return nil, fmt.Errorf("flood zones: status %d: %v", response.StatusCode, err)
		}
		if body.Error != nil {
			return nil, fmt.Errorf("flood zones: %s", body.Error.Message)
		}
		for _, feature := range body.Features {
			zone := FloodZone{Risk: floodRisk(feature.Attributes.Special, feature.Attributes.Subtype)}
			zone.west, zone.south, zone.east, zone.north = math.Inf(1), math.Inf(1), math.Inf(-1), math.Inf(-1)
			for _, ring := range feature.Geometry.Rings {
				points := make([][2]float64, 0, len(ring))
				for _, vertex := range ring {
					if len(vertex) < 2 {
						continue
					}
					points = append(points, [2]float64{vertex[0], vertex[1]})
					zone.west, zone.east = math.Min(zone.west, vertex[0]), math.Max(zone.east, vertex[0])
					zone.south, zone.north = math.Min(zone.south, vertex[1]), math.Max(zone.north, vertex[1])
				}
				zone.Rings = append(zone.Rings, points)
			}
			if zone.Risk > 0 && len(zone.Rings) > 0 {
				zones = append(zones, zone)
			}
		}
		if !body.Exceeded {
			break
		}
	}
	return zones, nil
}

func pointInZone(zone FloodZone, longitude, latitude float64) bool {
	if longitude < zone.west || longitude > zone.east || latitude < zone.south || latitude > zone.north {
		return false
	}
	inside := false
	for _, ring := range zone.Rings {
		for i, j := 0, len(ring)-1; i < len(ring); j, i = i, i+1 {
			a, b := ring[i], ring[j]
			if (a[1] > latitude) != (b[1] > latitude) &&
				longitude < (b[0]-a[0])*(latitude-a[1])/(b[1]-a[1])+a[0] {
				inside = !inside
			}
		}
	}
	return inside
}

func floodField(zones []FloodZone, latitude, longitude, span float64, grid int) [][]float64 {
	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	cell := span / float64(grid)
	values := make([][]float64, grid)
	for r := range values {
		values[r] = make([]float64, grid)
		for c := range values[r] {
			x, y := (float64(c)+0.5)*cell, (float64(r)+0.5)*cell
			pointLongitude := longitude + (x-span/2)/perDegreeLon
			pointLatitude := latitude - (y-span/2)/metersPerDegreeLat
			risk := 0.0
			for _, zone := range zones {
				if zone.Risk > risk && pointInZone(zone, pointLongitude, pointLatitude) {
					risk = zone.Risk
				}
			}
			values[r][c] = risk
		}
	}
	return values
}

type floodEntry struct {
	layer Layer
	at    time.Time
}

type floodCache struct {
	mu      sync.Mutex
	entries map[string]floodEntry
}

func (service *LayerService) WithFlood(source FloodSource) *LayerService {
	service.flood = source
	service.floodCache = &floodCache{entries: map[string]floodEntry{}}
	return service
}

func (service *LayerService) FloodLayer(ctx context.Context, latitude, longitude, span float64, grid int) (Layer, bool) {
	if service.flood == nil || span > FloodMaxSpan {
		return Layer{}, false
	}
	key := fmt.Sprintf("%.4f,%.4f,%.0f,%d", latitude, longitude, span, grid)
	cache := service.floodCache
	cache.mu.Lock()
	entry, hit := cache.entries[key]
	cache.mu.Unlock()
	if hit && time.Since(entry.at) < floodCacheTTL {
		return entry.layer, true
	}

	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	halfLon := span * 0.55 / perDegreeLon
	halfLat := span * 0.55 / metersPerDegreeLat
	zones, err := service.flood.Zones(ctx, longitude-halfLon, latitude-halfLat, longitude+halfLon, latitude+halfLat)
	if err != nil {
		slog.Error("Flood zones", "error", err)
		return Layer{}, false
	}
	layer := Layer{
		ID: "flood", Label: "Flood risk", Kind: LayerRisk,
		Values: floodField(zones, latitude, longitude, span, grid),
		Low:    0, High: 1,
		Source: "FEMA National Flood Hazard Layer", SourceURL: femaSourceURL,
		Zips: len(zones),
	}
	cache.mu.Lock()
	if len(cache.entries) >= floodCacheMax {
		cache.entries = map[string]floodEntry{}
	}
	cache.entries[key] = floodEntry{layer: layer, at: time.Now()}
	cache.mu.Unlock()
	return layer, true
}
