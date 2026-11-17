package geo

type Coordinates struct {
	Latitude  float64
	Longitude float64
}

type Place struct {
	City        string
	Region      string
	CountryCode string
}

const (
	maxLatitude        = 90
	maxLongitude       = 180
	areaPrecisionScale = 100
)
