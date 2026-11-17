package geo

import (
	"context"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"strconv"
)

type PlaceFinder interface {
	PlaceAt(ctx context.Context, at Coordinates) (Place, error)
}

type HTTPHandler struct {
	geo PlaceFinder
}

func NewHTTPHandler(geo PlaceFinder) *HTTPHandler {
	return &HTTPHandler{geo: geo}
}

type placeView struct {
	City    string `json:"city"`
	Region  string `json:"region"`
	Country string `json:"country"`
}

func writeGeoJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeGeoError(w http.ResponseWriter, status int, message string) {
	writeGeoJSON(w, status, map[string]string{"error": message})
}

func parseCoordinates(r *http.Request) (Coordinates, error) {
	latitude, latitudeErr := strconv.ParseFloat(r.URL.Query().Get("lat"), 64)
	longitude, longitudeErr := strconv.ParseFloat(r.URL.Query().Get("lon"), 64)
	if latitudeErr != nil || longitudeErr != nil {
		return Coordinates{}, ErrInvalidCoordinates
	}
	return Coordinates{Latitude: latitude, Longitude: longitude}, nil
}

func (handler *HTTPHandler) Reverse(w http.ResponseWriter, r *http.Request) {
	at, err := parseCoordinates(r)
	if err != nil {
		writeGeoError(w, http.StatusBadRequest, "lat and lon must be numbers")
		return
	}
	place, err := handler.geo.PlaceAt(r.Context(), at)
	switch {
	case errors.Is(err, ErrInvalidCoordinates):
		writeGeoError(w, http.StatusBadRequest, "lat or lon is out of range")
	case errors.Is(err, ErrNoPlace):
		writeGeoError(w, http.StatusNotFound, "no town found here")
	case err != nil:
		slog.Error("Reverse geocode", "error", err)
		writeGeoError(w, http.StatusServiceUnavailable, "could not look up your town right now")
	default:
		w.Header().Set("Cache-Control", "private, max-age=3600")
		writeGeoJSON(w, http.StatusOK, placeView{City: place.City, Region: place.Region, Country: place.CountryCode})
	}
}
