package market

import (
	"bufio"
	"bytes"
	_ "embed"
	"fmt"
	"math"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	LayerScore LayerKind = "score"

	schoolsLow       = 20.0
	schoolsHigh      = 80.0
	schoolsReach     = 8000.0
	schoolsSource    = "NCES / U.S. Dept. of Education EDFacts"
	schoolsSourceURL = "https://educationdata.urban.org/documentation/schools.html"
)

//go:embed schools.csv
var schoolsCSV []byte

var schoolsAsOf = time.Date(2018, time.June, 1, 0, 0, 0, 0, time.UTC)

var (
	schoolsOnce   sync.Once
	schoolsPoints []layerPoint
	schoolsErr    error
)

func DefaultSchoolPoints() ([]layerPoint, error) {
	schoolsOnce.Do(func() {
		scanner := bufio.NewScanner(bytes.NewReader(schoolsCSV))
		line := 0
		for scanner.Scan() {
			line++
			text := strings.TrimSpace(scanner.Text())
			if text == "" || strings.HasPrefix(text, "latitude,") {
				continue
			}
			fields := strings.Split(text, ",")
			if len(fields) != 4 {
				schoolsErr = fmt.Errorf("schools.csv line %d: want latitude,longitude,score,tested", line)
				return
			}
			latitude, errLatitude := strconv.ParseFloat(fields[0], 64)
			longitude, errLongitude := strconv.ParseFloat(fields[1], 64)
			score, errScore := strconv.ParseFloat(fields[2], 64)
			if errLatitude != nil || errLongitude != nil || errScore != nil {
				schoolsErr = fmt.Errorf("schools.csv line %d: bad numbers", line)
				return
			}
			schoolsPoints = append(schoolsPoints, layerPoint{latitude: latitude, longitude: longitude, value: score})
		}
	})
	return schoolsPoints, schoolsErr
}

func (service *LayerService) SchoolLayer(latitude, longitude, span float64, grid int) (Layer, bool) {
	points, err := DefaultSchoolPoints()
	if err != nil || len(points) == 0 {
		return Layer{}, false
	}
	perDegreeLon := metersPerDegreeLonAtEq * math.Cos(latitude*math.Pi/180)
	reach := span*math.Sqrt2/2 + schoolsReach
	var known []zipValue
	for _, point := range points {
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
	cell := span / float64(grid)
	scale := schoolsHigh - schoolsLow
	values := make([][]float64, grid)
	for r := range values {
		values[r] = make([]float64, grid)
		for c := range values[r] {
			blended := nearestBlend(known, (float64(c)+0.5)*cell, (float64(r)+0.5)*cell)
			values[r][c] = math.Round(math.Min(1, math.Max(0, (blended-schoolsLow)/scale))*100) / 100
		}
	}
	return Layer{
		ID: "schools", Label: "Schools", Kind: LayerScore, Values: values,
		Low: schoolsLow, High: schoolsHigh,
		Source: schoolsSource, SourceURL: schoolsSourceURL,
		AsOf: schoolsAsOf, Zips: len(known),
	}, true
}
