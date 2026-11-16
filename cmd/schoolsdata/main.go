package main

import (
	"encoding/csv"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"sort"
	"sync"
	"time"
)

const (
	apiBase       = "https://educationdata.urban.org/api/v1/schools"
	directoryYear = 2022
	scoreYear     = 2018
	allStudents   = "race=99&sex=99&lep=99&homeless=99&migrant=99&disability=99&foster_care=99&military_connected=99&econ_disadvantaged=99"
	attempts      = 5
	stateWorkers  = 3
)

var stateCodes = []int{
	1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32,
	33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 44, 45, 46, 47, 48, 49, 50, 51, 53, 54, 55, 56,
}

var testedGrades = []int{3, 4, 5, 6, 7, 8, 9}

type school struct {
	latitude, longitude float64
	score               float64
	tested              float64
}

type directoryRow struct {
	School    string   `json:"ncessch"`
	Latitude  *float64 `json:"latitude"`
	Longitude *float64 `json:"longitude"`
}

type assessmentRow struct {
	School    string   `json:"ncessch"`
	ReadValid *float64 `json:"read_test_num_valid"`
	ReadMidpt *float64 `json:"read_test_pct_prof_midpt"`
	MathValid *float64 `json:"math_test_num_valid"`
	MathMidpt *float64 `json:"math_test_pct_prof_midpt"`
}

var client = &http.Client{Timeout: 3 * time.Minute}

func fetch(path string, rows any) error {
	var last error
	for attempt := 1; attempt <= attempts; attempt++ {
		response, err := client.Get(apiBase + path)
		if err == nil {
			var body struct {
				Results json.RawMessage `json:"results"`
			}
			if response.StatusCode == http.StatusOK {
				err = json.NewDecoder(response.Body).Decode(&body)
				if err == nil {
					err = json.Unmarshal(body.Results, rows)
				}
			} else {
				err = fmt.Errorf("status %d", response.StatusCode)
			}
			_ = response.Body.Close()
			if err == nil {
				return nil
			}
		}
		last = err
		time.Sleep(time.Duration(attempt) * 3 * time.Second)
	}
	return fmt.Errorf("%s: %w", path, last)
}

func usable(value *float64) bool { return value != nil && *value >= 0 }

func loadState(code int) ([]school, error) {
	var directory []directoryRow
	if err := fetch(fmt.Sprintf("/ccd/directory/%d/?fips=%d", directoryYear, code), &directory); err != nil {
		return nil, err
	}
	places := map[string]directoryRow{}
	for _, row := range directory {
		if row.Latitude != nil && row.Longitude != nil && *row.Latitude != 0 {
			places[row.School] = row
		}
	}
	weighted := map[string]*[2]float64{}
	for _, grade := range testedGrades {
		var rows []assessmentRow
		path := fmt.Sprintf("/edfacts/assessments/%d/grade-%d/?fips=%d&%s", scoreYear, grade, code, allStudents)
		if err := fetch(path, &rows); err != nil {
			return nil, err
		}
		for _, row := range rows {
			total := weighted[row.School]
			if total == nil {
				total = &[2]float64{}
				weighted[row.School] = total
			}
			if usable(row.ReadMidpt) && usable(row.ReadValid) {
				total[0] += *row.ReadMidpt * *row.ReadValid
				total[1] += *row.ReadValid
			}
			if usable(row.MathMidpt) && usable(row.MathValid) {
				total[0] += *row.MathMidpt * *row.MathValid
				total[1] += *row.MathValid
			}
		}
	}
	var schools []school
	for id, total := range weighted {
		place, ok := places[id]
		if !ok || total[1] < 20 {
			continue
		}
		schools = append(schools, school{latitude: *place.Latitude, longitude: *place.Longitude, score: total[0] / total[1], tested: total[1]})
	}
	return schools, nil
}

func main() {
	if len(os.Args) != 2 {
		slog.Error("usage: schoolsdata <output.csv>")
		os.Exit(1)
	}
	var mu sync.Mutex
	var all []school
	var failed []int
	queue := make(chan int)
	var wait sync.WaitGroup
	for worker := 0; worker < stateWorkers; worker++ {
		wait.Add(1)
		go func() {
			defer wait.Done()
			for code := range queue {
				schools, err := loadState(code)
				mu.Lock()
				if err != nil {
					failed = append(failed, code)
					slog.Error("state failed", "fips", code, "error", err)
				} else {
					all = append(all, schools...)
					slog.Info("state loaded", "fips", code, "schools", len(schools))
				}
				mu.Unlock()
			}
		}()
	}
	for _, code := range stateCodes {
		queue <- code
	}
	close(queue)
	wait.Wait()
	if len(failed) > 0 {
		slog.Error("incomplete", "failed", failed)
		os.Exit(1)
	}
	sort.Slice(all, func(i, j int) bool {
		if all[i].latitude != all[j].latitude {
			return all[i].latitude < all[j].latitude
		}
		return all[i].longitude < all[j].longitude
	})
	file, err := os.Create(os.Args[1])
	if err != nil {
		slog.Error("create output", "error", err)
		os.Exit(1)
	}
	defer func() { _ = file.Close() }()
	writer := csv.NewWriter(file)
	_ = writer.Write([]string{"latitude", "longitude", "score", "tested"})
	for _, entry := range all {
		_ = writer.Write([]string{
			fmt.Sprintf("%.4f", entry.latitude), fmt.Sprintf("%.4f", entry.longitude),
			fmt.Sprintf("%.1f", entry.score), fmt.Sprintf("%.0f", entry.tested),
		})
	}
	writer.Flush()
	slog.Info("written", "schools", len(all))
}
