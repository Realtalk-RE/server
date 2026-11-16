package uploads

import (
	"context"
	"errors"
	"time"
)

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
	ContentTypeHEIC ContentType = "image/heic"
	ContentTypeMP4  ContentType = "video/mp4"
	ContentTypePDF  ContentType = "application/pdf"
)

const (
	MaxImageBytes     int64 = 15 << 20
	MaxVideoBytes     int64 = 500 << 20
	MaxDocumentBytes  int64 = 25 << 20
	UploadURLLifetime       = 5 * time.Minute
	AccountKeyPrefix        = "users"
	DefaultRegion           = "auto"
)

type UploadRequest struct {
	ContentType ContentType `json:"content_type"`
	SizeBytes   int64       `json:"size_bytes"`
}

type ObjectUpload struct {
	Key         string
	ContentType ContentType
	SizeBytes   int64
	Lifetime    time.Duration
}

type PresignedUpload struct {
	Method    string            `json:"method"`
	URL       string            `json:"url"`
	Key       string            `json:"key"`
	Headers   map[string]string `json:"headers"`
	ExpiresAt time.Time         `json:"expires_at"`
}

type Presigner interface {
	PresignPut(ctx context.Context, upload ObjectUpload) (string, error)
}

var (
	ErrInvalidUpload        = errors.New("invalid upload")
	ErrUploadsNotConfigured = errors.New("uploads not configured")
)
