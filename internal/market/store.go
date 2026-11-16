package market

import (
	"context"
	"encoding/csv"
	"errors"
	"fmt"
	"io"
	"net/http"
	"sort"
	"strconv"
	"time"
)

// zoriURL is Zillow's public metro-level ZORI file: smoothed, all homes plus
// multifamily, one row per metro and one column per month. No key needed.
const zoriURL = "https://files.zillowstatic.com/research/public_csvs/zori/Metro_zori_uc_sfrcondomfr_sm_month.csv"

// maxZORIBytes bounds a metro download; the file is about 1 MB today.
const maxZORIBytes = 32 << 20

// maxZipBytes bounds a zip-code download; ZHVI by zip is about 124 MB.
const maxZipBytes = 512 << 20

// Zip-code files: Zillow's same indexes, one row per zip instead of per
// metro (RegionName is the zip). Used for the map's info views.
const (
	zipZORIURL = "https://files.zillowstatic.com/research/public_csvs/zori/Zip_zori_uc_sfrcondomfr_sm_month.csv"
	zipZHVIURL = "https://files.zillowstatic.com/research/public_csvs/zhvi/Zip_zhvi_uc_sfrcondo_tier_0.33_0.67_sm_sa_month.csv"
)

// zipMonthsKept is how much of each zip's history is kept: enough for a
// one-year change. The full files go back to 2000.
const zipMonthsKept = 13

// ZillowRentSource downloads one of Zillow's wide monthly CSVs. keep and
// lastN, when set, drop every other region and all but the last lastN
// months while streaming, so a 124 MB file never sits in memory.
type ZillowRentSource struct {
	url        string
	httpClient *http.Client
	maxBytes   int64
	keep       func(region string) bool
	lastN      int
}

// NewZillowZipRentSource reads ZORI by zip, for the zips keep accepts.
func NewZillowZipRentSource(keep func(string) bool) *ZillowRentSource {
	return &ZillowRentSource{url: zipZORIURL, httpClient: &http.Client{Timeout: 2 * time.Minute},
		maxBytes: maxZipBytes, keep: keep, lastN: zipMonthsKept}
}

// NewZillowZipValueSource reads ZHVI by zip, for the zips keep accepts.
func NewZillowZipValueSource(keep func(string) bool) *ZillowRentSource {
	return &ZillowRentSource{url: zipZHVIURL, httpClient: &http.Client{Timeout: 5 * time.Minute},
		maxBytes: maxZipBytes, keep: keep, lastN: zipMonthsKept}
}

// zhviURL is Zillow's public metro-level Home Value Index (ZHVI): typical
// home value, mid-tier single-family and condo, smoothed and seasonally
// adjusted. Same wide layout as ZORI, so the same parser reads it.
const zhviURL = "https://files.zillowstatic.com/research/public_csvs/zhvi/Metro_zhvi_uc_sfrcondo_tier_0.33_0.67_sm_sa_month.csv"

// NewZillowRentSource returns a source reading Zillow's published file.
func NewZillowRentSource() *ZillowRentSource {
	return &ZillowRentSource{url: zoriURL, httpClient: &http.Client{Timeout: 30 * time.Second}}
}

// NewZillowValueSource returns a source reading ZHVI (home values) instead
// of ZORI (rents). Its MetroRents returns home values.
func NewZillowValueSource() *ZillowRentSource {
	return &ZillowRentSource{url: zhviURL, httpClient: &http.Client{Timeout: 30 * time.Second}}
}

// MetroRents downloads and parses the file.
func (source *ZillowRentSource) MetroRents(ctx context.Context) (map[string][]Point, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, source.url, nil)
	if err != nil {
		return nil, fmt.Errorf("build zori request: %w", err)
	}
	response, err := source.httpClient.Do(request)
	if err != nil {
		return nil, fmt.Errorf("download zori: %w", err)
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("download zori: status %d", response.StatusCode)
	}
	limit := source.maxBytes
	if limit == 0 {
		limit = maxZORIBytes
	}
	return parseWide(io.LimitReader(response.Body, limit), source.keep, source.lastN)
}

// parseZORI reads a whole wide CSV, every region and month.
func parseZORI(reader io.Reader) (map[string][]Point, error) {
	return parseWide(reader, nil, 0)
}

// parseWide reads Zillow's wide CSV into one series per RegionName, oldest
// first. Empty cells (months before a region was covered) are skipped. The
// month columns start at the first header that is a date: after five
// columns in metro files, nine in zip files (which add State, City, Metro
// and CountyName). keep (nil keeps all) filters regions and lastN (0 keeps
// all) trims each series, both while streaming.
func parseWide(reader io.Reader, keep func(string) bool, lastN int) (map[string][]Point, error) {
	rows := csv.NewReader(reader)
	rows.ReuseRecord = true
	header, err := rows.Read()
	if err != nil {
		return nil, fmt.Errorf("read zori header: %w", err)
	}
	first := -1
	for i := 3; i < len(header); i++ {
		if _, err := time.Parse("2006-01-02", header[i]); err == nil {
			first = i
			break
		}
	}
	if len(header) < 3 || header[2] != "RegionName" || first < 0 {
		return nil, errors.New("read zori header: unexpected columns")
	}
	months := make([]time.Time, len(header))
	for i := first; i < len(header); i++ {
		day, err := time.Parse("2006-01-02", header[i])
		if err != nil {
			return nil, fmt.Errorf("read zori month %q: %w", header[i], err)
		}
		months[i] = time.Date(day.Year(), day.Month(), 1, 0, 0, 0, 0, time.UTC)
	}
	start := first
	if lastN > 0 && len(header)-lastN > first {
		start = len(header) - lastN
	}

	result := map[string][]Point{}
	for {
		row, err := rows.Read()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return nil, fmt.Errorf("read zori row: %w", err)
		}
		if len(row) < 3 || (keep != nil && !keep(row[2])) {
			continue
		}
		var points []Point
		for i := start; i < len(row) && i < len(months); i++ {
			if row[i] == "" {
				continue
			}
			value, err := strconv.ParseFloat(row[i], 64)
			if err != nil {
				continue
			}
			points = append(points, Point{Month: months[i], Value: value})
		}
		sort.Slice(points, func(a, b int) bool { return points[a].Month.Before(points[b].Month) })
		result[row[2]] = points
	}
	return result, nil
}
