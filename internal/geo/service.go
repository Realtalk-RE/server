package geo

import (
	"context"
	"errors"
	"fmt"
	"math"
)

var (
	ErrInvalidCoordinates = errors.New("latitude and longitude are out of range")
	ErrNoPlace            = errors.New("no place found for these coordinates")
)

type PlaceSource interface {
	PlaceAt(ctx context.Context, at Coordinates) (Place, error)
}

type GeoService struct {
	source PlaceSource
}

func NewGeoService(source PlaceSource) *GeoService {
	return &GeoService{source: source}
}

func validateCoordinates(at Coordinates) error {
	inRange := math.Abs(at.Latitude) <= maxLatitude && math.Abs(at.Longitude) <= maxLongitude
	if math.IsNaN(at.Latitude) || math.IsNaN(at.Longitude) || !inRange {
		return ErrInvalidCoordinates
	}
	return nil
}

func roundToArea(at Coordinates) Coordinates {
	round := func(value float64) float64 {
		return math.Round(value*areaPrecisionScale) / areaPrecisionScale
	}
	return Coordinates{Latitude: round(at.Latitude), Longitude: round(at.Longitude)}
}

func (service *GeoService) PlaceAt(ctx context.Context, at Coordinates) (Place, error) {
	if err := validateCoordinates(at); err != nil {
		return Place{}, err
	}
	place, err := service.source.PlaceAt(ctx, roundToArea(at))
	if err != nil {
		return Place{}, fmt.Errorf("look up place: %w", err)
	}
	if place.City == "" {
		return Place{}, ErrNoPlace
	}
	return place, nil
}
