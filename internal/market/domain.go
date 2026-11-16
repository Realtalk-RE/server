// Package market serves market data for the web app's charts: monthly median
// rent per metro, from Zillow's public Observed Rent Index (ZORI).
package market

import (
	"context"
	"time"
)

// T Y P E S --------------------------------------- //

// Code is a market's short code, as the web app's masthead and map use it
// ("PHX").
type Code string

// Market is one metro the app tracks. Region is its RegionName in Zillow's
// metro files, which is how its row is found.
type Market struct {
	Code   Code
	Name   string
	Region string
	// The web map's area is laid around this point (see the map's
	// SearchMap center), 9 km across.
	Latitude  float64
	Longitude float64
}

// Markets is the closed set of metros served - the same markets the web
// app's menu lists. A code outside it is ErrUnknownMarket.
var Markets = map[Code]Market{
	"PHX": {Code: "PHX", Name: "Phoenix", Region: "Phoenix, AZ", Latitude: 33.4152, Longitude: -111.8315},
	"AUS": {Code: "AUS", Name: "Austin", Region: "Austin, TX", Latitude: 30.2672, Longitude: -97.7431},
	"DFW": {Code: "DFW", Name: "Dallas–Fort Worth", Region: "Dallas, TX", Latitude: 32.7767, Longitude: -96.797},
	"IND": {Code: "IND", Name: "Indianapolis", Region: "Indianapolis, IN", Latitude: 39.7684, Longitude: -86.1581},
	"LAS": {Code: "LAS", Name: "Las Vegas", Region: "Las Vegas, NV", Latitude: 36.1699, Longitude: -115.1398},
	// DAL is the older code for Dallas, kept so existing links keep working.
	"DAL": {Code: "DAL", Name: "Dallas", Region: "Dallas, TX", Latitude: 32.7767, Longitude: -96.797},
}

// Point is one month's value. Month is the first day of that month, UTC.
type Point struct {
	Month time.Time
	Value float64
}

// RentTrend is one market's recent monthly median rent, oldest first.
type RentTrend struct {
	Market Market
	Points []Point
}

// RentSource reads every metro's monthly rent series, keyed by Zillow
// RegionName.
type RentSource interface {
	MetroRents(ctx context.Context) (map[string][]Point, error)
}
