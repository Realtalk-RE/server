package uploads

import "errors"

type Config struct {
	Endpoint        string
	Bucket          string
	Region          string
	AccessKeyID     string
	SecretAccessKey string
	ForcePathStyle  bool
	PublicURL       string
}

type ContentType string

const (
	ContentTypeJPEG ContentType = "image/jpeg"
	ContentTypePNG  ContentType = "image/png"
	ContentTypeWebP ContentType = "image/webp"
)

const (
	MaxImageBytes int64 = 15 << 20
	DefaultRegion       = "auto"
)

var (
	ErrUploadsNotConfigured = errors.New("uploads not configured")
)
