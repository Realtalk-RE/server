package listings

import (
	"errors"
	"strconv"
	"strings"
)

var ErrInvalidBoundingBox = errors.New("bbox must be west,south,east,north")

type BoundingBox struct {
	West  float64
	South float64
	East  float64
	North float64
}

func ParseBoundingBox(raw string) (BoundingBox, bool, error) {
	if strings.TrimSpace(raw) == "" {
		return BoundingBox{}, false, nil
	}
	parts := strings.Split(raw, ",")
	if len(parts) != 4 {
		return BoundingBox{}, false, ErrInvalidBoundingBox
	}
	var values [4]float64
	for i, part := range parts {
		value, err := strconv.ParseFloat(strings.TrimSpace(part), 64)
		if err != nil {
			return BoundingBox{}, false, ErrInvalidBoundingBox
		}
		values[i] = value
	}
	box := BoundingBox{West: values[0], South: values[1], East: values[2], North: values[3]}
	if box.West >= box.East || box.South >= box.North || box.West < -180 || box.East > 180 || box.South < -90 || box.North > 90 {
		return BoundingBox{}, false, ErrInvalidBoundingBox
	}
	return box, true, nil
}

func (box BoundingBox) Contains(latitude, longitude float64) bool {
	return latitude >= box.South && latitude <= box.North && longitude >= box.West && longitude <= box.East
}

func FilterByBox(items []Listing, box BoundingBox) []Listing {
	inside := make([]Listing, 0, len(items))
	for _, item := range items {
		if box.Contains(item.Latitude, item.Longitude) {
			inside = append(inside, item)
		}
	}
	return inside
}
