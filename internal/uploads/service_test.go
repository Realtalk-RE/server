package uploads

import (
	"context"
	"errors"
	"testing"
	"time"

	"github.com/google/uuid"
)

type stubPresigner struct {
	received ObjectUpload
	url      string
	err      error
}

func (stub *stubPresigner) PresignPut(_ context.Context, upload ObjectUpload) (string, error) {
	stub.received = upload
	return stub.url, stub.err
}

var (
	testAccountID = uuid.MustParse("11111111-1111-1111-1111-111111111111")
	testObjectID  = uuid.MustParse("22222222-2222-2222-2222-222222222222")
	testNow       = time.Date(2026, 11, 16, 12, 0, 0, 0, time.UTC)
)

func newTestService(presigner Presigner) *UploadService {
	service := NewUploadService(presigner)
	service.now = func() time.Time { return testNow }
	service.newID = func() uuid.UUID { return testObjectID }
	return service
}

func TestCreateUploadScopesKeyToAccountAndSignsTypeAndSize(t *testing.T) {
	presigner := &stubPresigner{url: "https://bucket.example/signed"}
	upload, err := newTestService(presigner).CreateUpload(context.Background(), testAccountID, UploadRequest{ContentType: ContentTypeJPEG, SizeBytes: 2048})
	if err != nil {
		t.Fatalf("CreateUpload: %v", err)
	}

	wantKey := "users/11111111-1111-1111-1111-111111111111/22222222-2222-2222-2222-222222222222.jpg"
	if upload.Key != wantKey || presigner.received.Key != wantKey {
		t.Fatalf("key = %q, presigned %q; want %q", upload.Key, presigner.received.Key, wantKey)
	}
	if presigner.received.ContentType != ContentTypeJPEG || presigner.received.SizeBytes != 2048 {
		t.Fatalf("presigned %+v; want jpeg of 2048 bytes", presigner.received)
	}
	if presigner.received.Lifetime != UploadURLLifetime {
		t.Fatalf("lifetime = %v; want %v", presigner.received.Lifetime, UploadURLLifetime)
	}
	if upload.Method != "PUT" || upload.URL != presigner.url {
		t.Fatalf("upload = %+v", upload)
	}
	if upload.Headers["Content-Type"] != "image/jpeg" || upload.Headers["Content-Length"] != "2048" {
		t.Fatalf("headers = %v", upload.Headers)
	}
	if !upload.ExpiresAt.Equal(testNow.Add(UploadURLLifetime)) {
		t.Fatalf("expires_at = %v", upload.ExpiresAt)
	}
}

func TestCreateUploadRejectsInvalidRequestsWithoutSigning(t *testing.T) {
	cases := []struct {
		name    string
		request UploadRequest
	}{
		{"unknown content type", UploadRequest{ContentType: "text/html", SizeBytes: 10}},
		{"empty content type", UploadRequest{SizeBytes: 10}},
		{"zero size", UploadRequest{ContentType: ContentTypePNG}},
		{"negative size", UploadRequest{ContentType: ContentTypePNG, SizeBytes: -1}},
		{"image over limit", UploadRequest{ContentType: ContentTypeWebP, SizeBytes: MaxImageBytes + 1}},
		{"video over limit", UploadRequest{ContentType: ContentTypeMP4, SizeBytes: MaxVideoBytes + 1}},
		{"document over limit", UploadRequest{ContentType: ContentTypePDF, SizeBytes: MaxDocumentBytes + 1}},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			presigner := &stubPresigner{url: "unused"}
			_, err := newTestService(presigner).CreateUpload(context.Background(), testAccountID, tc.request)
			if !errors.Is(err, ErrInvalidUpload) {
				t.Fatalf("err = %v; want ErrInvalidUpload", err)
			}
			if presigner.received.Key != "" {
				t.Fatalf("presigner was called for an invalid request")
			}
		})
	}
}

func TestCreateUploadAcceptsEachTypeAtItsLimit(t *testing.T) {
	cases := map[ContentType]string{
		ContentTypeJPEG: "jpg",
		ContentTypePNG:  "png",
		ContentTypeWebP: "webp",
		ContentTypeHEIC: "heic",
		ContentTypeMP4:  "mp4",
		ContentTypePDF:  "pdf",
	}
	for contentType, extension := range cases {
		limit, _ := maxBytesFor(contentType)
		upload, err := newTestService(&stubPresigner{url: "u"}).CreateUpload(context.Background(), testAccountID, UploadRequest{ContentType: contentType, SizeBytes: limit})
		if err != nil {
			t.Fatalf("%s at limit: %v", contentType, err)
		}
		if got := upload.Key[len(upload.Key)-len(extension):]; got != extension {
			t.Fatalf("%s key %q; want .%s", contentType, upload.Key, extension)
		}
	}
}

func TestCreateUploadWrapsPresignerFailureAsInternal(t *testing.T) {
	_, err := newTestService(&stubPresigner{err: errors.New("boom")}).CreateUpload(context.Background(), testAccountID, UploadRequest{ContentType: ContentTypePNG, SizeBytes: 1})
	if err == nil || errors.Is(err, ErrInvalidUpload) {
		t.Fatalf("err = %v; want a non-validation error", err)
	}
}
