package uploads

import (
	"context"
	"fmt"
	"net/http"
	"strconv"
	"time"

	"github.com/google/uuid"
)

type UploadService struct {
	presigner Presigner
	now       func() time.Time
	newID     func() uuid.UUID
}

func NewUploadService(presigner Presigner) *UploadService {
	return &UploadService{presigner: presigner, now: time.Now, newID: uuid.New}
}

func (service *UploadService) CreateUpload(ctx context.Context, accountID uuid.UUID, request UploadRequest) (PresignedUpload, error) {
	upload, err := validateUploadRequest(request)
	if err != nil {
		return PresignedUpload{}, err
	}
	object := ObjectUpload{
		Key:         objectKeyFor(accountID, service.newID(), upload.ContentType),
		ContentType: upload.ContentType,
		SizeBytes:   upload.SizeBytes,
		Lifetime:    UploadURLLifetime,
	}
	signedURL, err := service.presigner.PresignPut(ctx, object)
	if err != nil {
		return PresignedUpload{}, fmt.Errorf("presign upload: %w", err)
	}
	return PresignedUpload{
		Method: http.MethodPut,
		URL:    signedURL,
		Key:    object.Key,
		Headers: map[string]string{
			"Content-Type":   string(object.ContentType),
			"Content-Length": strconv.FormatInt(object.SizeBytes, 10),
		},
		ExpiresAt: service.now().Add(object.Lifetime).UTC(),
	}, nil
}

func validateUploadRequest(request UploadRequest) (UploadRequest, error) {
	limit, allowed := maxBytesFor(request.ContentType)
	if !allowed {
		return UploadRequest{}, fmt.Errorf("%w: content_type %q is not accepted", ErrInvalidUpload, request.ContentType)
	}
	if request.SizeBytes <= 0 {
		return UploadRequest{}, fmt.Errorf("%w: size_bytes must be greater than zero", ErrInvalidUpload)
	}
	if request.SizeBytes > limit {
		return UploadRequest{}, fmt.Errorf("%w: size_bytes must be at most %d for %s", ErrInvalidUpload, limit, request.ContentType)
	}
	return UploadRequest{ContentType: request.ContentType, SizeBytes: request.SizeBytes}, nil
}

func maxBytesFor(contentType ContentType) (int64, bool) {
	switch contentType {
	case ContentTypeJPEG, ContentTypePNG, ContentTypeWebP, ContentTypeHEIC:
		return MaxImageBytes, true
	case ContentTypeMP4:
		return MaxVideoBytes, true
	case ContentTypePDF:
		return MaxDocumentBytes, true
	default:
		return 0, false
	}
}

func extensionFor(contentType ContentType) string {
	switch contentType {
	case ContentTypeJPEG:
		return "jpg"
	case ContentTypePNG:
		return "png"
	case ContentTypeWebP:
		return "webp"
	case ContentTypeHEIC:
		return "heic"
	case ContentTypeMP4:
		return "mp4"
	case ContentTypePDF:
		return "pdf"
	default:
		return "bin"
	}
}

func objectKeyFor(accountID, objectID uuid.UUID, contentType ContentType) string {
	return fmt.Sprintf("%s/%s/%s.%s", AccountKeyPrefix, accountID, objectID, extensionFor(contentType))
}
