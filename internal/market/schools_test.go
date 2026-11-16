package market

import "testing"

func TestSchoolPointsCoverTheCountry(t *testing.T) {
	points, err := DefaultSchoolPoints()
	if err != nil {
		t.Fatal(err)
	}
	if len(points) < 50000 {
		t.Fatalf("only %d scored schools", len(points))
	}
	for _, point := range points {
		if point.value < 0 || point.value > 100 {
			t.Fatalf("score %v outside 0..100", point.value)
		}
	}
}

func TestSchoolLayerPaintsScoresAroundThePhoenixView(t *testing.T) {
	center := Markets["PHX"]
	service := NewLayerService(nil, zipSource{}, zipSource{})
	layer, ok := service.SchoolLayer(center.Latitude, center.Longitude, 16000, 12)
	if !ok {
		t.Fatal("expected a schools layer for Phoenix")
	}
	if layer.ID != "schools" || layer.Kind != LayerScore || layer.Low != schoolsLow || layer.High != schoolsHigh || layer.AsOf.Year() != 2018 {
		t.Fatalf("layer = %+v", layer)
	}
	spread := map[float64]bool{}
	for _, row := range layer.Values {
		for _, cell := range row {
			if cell < 0 || cell > 1 {
				t.Fatalf("cell %v outside 0..1", cell)
			}
			spread[cell] = true
		}
	}
	if len(spread) < 5 {
		t.Fatalf("a metro view should show variation, got %d distinct values", len(spread))
	}
}

func TestSchoolLayerIsLeftOutOverOpenOcean(t *testing.T) {
	service := NewLayerService(nil, zipSource{}, zipSource{})
	if _, ok := service.SchoolLayer(0, -140, 20000, 8); ok {
		t.Fatal("no schools exist there")
	}
}
