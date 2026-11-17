package geo

import (
	"context"
	"errors"
	"testing"
)

type fakePlaceSource struct {
	place Place
	err   error
	got   Coordinates
}

func (source *fakePlaceSource) PlaceAt(_ context.Context, at Coordinates) (Place, error) {
	source.got = at
	return source.place, source.err
}

func TestPlaceAtRejectsOutOfRangeCoordinates(t *testing.T) {
	service := NewGeoService(&fakePlaceSource{})
	for _, at := range []Coordinates{{Latitude: 91, Longitude: 0}, {Latitude: 0, Longitude: -181}} {
		if _, err := service.PlaceAt(context.Background(), at); !errors.Is(err, ErrInvalidCoordinates) {
			t.Fatalf("PlaceAt(%v) error = %v, want ErrInvalidCoordinates", at, err)
		}
	}
}

func TestPlaceAtRoundsCoordinatesBeforeLookup(t *testing.T) {
	source := &fakePlaceSource{place: Place{City: "Phoenix"}}
	if _, err := NewGeoService(source).PlaceAt(context.Background(), Coordinates{Latitude: 33.44838, Longitude: -112.07404}); err != nil {
		t.Fatal(err)
	}
	if want := (Coordinates{Latitude: 33.45, Longitude: -112.07}); source.got != want {
		t.Fatalf("source got %v, want %v", source.got, want)
	}
}

func TestPlaceAtReportsNoPlaceWhenCityIsEmpty(t *testing.T) {
	service := NewGeoService(&fakePlaceSource{})
	if _, err := service.PlaceAt(context.Background(), Coordinates{Latitude: 0, Longitude: 0}); !errors.Is(err, ErrNoPlace) {
		t.Fatalf("error = %v, want ErrNoPlace", err)
	}
}

func TestPlaceFromFallsBackToLocalityAndSplitsRegion(t *testing.T) {
	place := placeFrom(bigDataCloudReply{Locality: "Tempe", PrincipalSubdivisionCode: "US-AZ", CountryCode: "US"})
	if want := (Place{City: "Tempe", Region: "AZ", CountryCode: "US"}); place != want {
		t.Fatalf("placeFrom = %v, want %v", place, want)
	}
}
