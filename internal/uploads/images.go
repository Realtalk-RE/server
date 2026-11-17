package uploads

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"mime"
	"net/http"
	"strings"
	"time"

	"github.com/google/uuid"
)

const (
	MaxMirroredImageBytes int64 = 10 << 20
	mirrorFetchTimeout          = 20 * time.Second
	maxMirrorRedirects          = 3
	mirrorKeyPrefix             = "articles"
	mirrorHashLength            = 16
	sniffLength                 = 512
)

type PictureRejectedError struct {
	Reason string
}

func (err PictureRejectedError) Error() string {
	return err.Reason
}

type ObjectStore interface {
	PutObject(ctx context.Context, key string, contentType ContentType, body []byte) error
	PublicURL(key string) string
}

var mirroredExtensions = map[ContentType]string{
	ContentTypeJPEG: "jpg",
	ContentTypePNG:  "png",
	ContentTypeWebP: "webp",
}

type ImageMirror struct {
	objects ObjectStore
	client  *http.Client
}

func NewImageMirror(objects ObjectStore, transport http.RoundTripper) *ImageMirror {
	if transport == nil {
		transport = http.DefaultTransport
	}
	return &ImageMirror{
		objects: objects,
		client: &http.Client{
			Transport:     transport,
			Timeout:       mirrorFetchTimeout,
			CheckRedirect: checkMirrorRedirect,
		},
	}
}

func (mirror *ImageMirror) Mirror(ctx context.Context, articleID uuid.UUID, sourceURL string) (string, error) {
	link := strings.TrimSpace(sourceURL)
	if strings.HasPrefix(link, mirror.objects.PublicURL("")) {
		return link, nil
	}
	if !isHTTPSLink(link) {
		return "", PictureRejectedError{Reason: "the picture link must be https"}
	}

	body, contentType, err := mirror.download(ctx, link)
	if err != nil {
		return "", err
	}
	return mirror.store(ctx, articleID, body, contentType)
}

func (mirror *ImageMirror) StoreUpload(ctx context.Context, articleID uuid.UUID, body []byte) (string, error) {
	if int64(len(body)) > MaxMirroredImageBytes {
		return "", PictureRejectedError{Reason: "the picture is larger than 10 MB"}
	}
	contentType, err := sniffImage(body)
	if err != nil {
		return "", err
	}
	return mirror.store(ctx, articleID, body, contentType)
}

func (mirror *ImageMirror) store(ctx context.Context, articleID uuid.UUID, body []byte, contentType ContentType) (string, error) {
	publicBase := mirror.objects.PublicURL("")
	if !isHTTPSLink(publicBase) {
		return "", errors.New("the article picture link base must be https; set SITE_URL")
	}
	digest := sha256.Sum256(body)
	key := fmt.Sprintf("%s/%s/%s.%s", mirrorKeyPrefix, articleID, hex.EncodeToString(digest[:])[:mirrorHashLength], mirroredExtensions[contentType])
	if err := mirror.objects.PutObject(ctx, key, contentType, body); err != nil {
		return "", fmt.Errorf("store picture: %w", err)
	}
	return mirror.objects.PublicURL(key), nil
}

func (mirror *ImageMirror) download(ctx context.Context, link string) ([]byte, ContentType, error) {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, link, nil)
	if err != nil {
		return nil, "", PictureRejectedError{Reason: "the picture link is not valid"}
	}
	response, err := mirror.client.Do(request)
	if err != nil {
		return nil, "", PictureRejectedError{Reason: "the picture could not be downloaded"}
	}
	defer response.Body.Close()

	if response.StatusCode != http.StatusOK {
		return nil, "", PictureRejectedError{Reason: fmt.Sprintf("the picture link returned status %d", response.StatusCode)}
	}
	if response.ContentLength > MaxMirroredImageBytes {
		return nil, "", PictureRejectedError{Reason: "the picture is larger than 10 MB"}
	}
	declared, err := declaredImageType(response.Header.Get("Content-Type"))
	if err != nil {
		return nil, "", err
	}

	body, err := io.ReadAll(io.LimitReader(response.Body, MaxMirroredImageBytes+1))
	if err != nil {
		return nil, "", PictureRejectedError{Reason: "the picture could not be read"}
	}
	if int64(len(body)) > MaxMirroredImageBytes {
		return nil, "", PictureRejectedError{Reason: "the picture is larger than 10 MB"}
	}
	sniffed, err := sniffImage(body)
	if err != nil {
		return nil, "", err
	}
	if sniffed != declared {
		return nil, "", PictureRejectedError{Reason: fmt.Sprintf("the file is %q but its content is %q", declared, sniffed)}
	}
	return body, declared, nil
}

func sniffImage(body []byte) (ContentType, error) {
	sniffed := ContentType(http.DetectContentType(body[:min(len(body), sniffLength)]))
	if _, ok := mirroredExtensions[sniffed]; !ok {
		return "", PictureRejectedError{Reason: fmt.Sprintf("the file's content is %q; pictures must be JPEG, PNG or WebP", sniffed)}
	}
	return sniffed, nil
}

func declaredImageType(header string) (ContentType, error) {
	mediaType, _, err := mime.ParseMediaType(header)
	if err != nil {
		return "", PictureRejectedError{Reason: "the picture has no usable content type"}
	}
	contentType := ContentType(strings.ToLower(mediaType))
	if _, ok := mirroredExtensions[contentType]; !ok {
		return "", PictureRejectedError{Reason: fmt.Sprintf("pictures must be JPEG, PNG or WebP, not %q", mediaType)}
	}
	return contentType, nil
}

func checkMirrorRedirect(request *http.Request, via []*http.Request) error {
	if len(via) >= maxMirrorRedirects {
		return PictureRejectedError{Reason: "the picture link redirects too many times"}
	}
	if request.URL.Scheme != "https" {
		return PictureRejectedError{Reason: "the picture link redirects to a non-https address"}
	}
	return nil
}
