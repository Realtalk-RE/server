package uploads

import (
	"bytes"
	"context"
	"errors"
	"io"
	"net/http"
	"net/http/httptest"
	"regexp"
	"strings"
	"testing"

	"github.com/google/uuid"
)

type fakeObjects struct {
	base string
	puts []fakePut
}

type fakePut struct {
	key         string
	contentType ContentType
	body        []byte
}

func (fake *fakeObjects) PutObject(_ context.Context, key string, contentType ContentType, body []byte) error {
	fake.puts = append(fake.puts, fakePut{key: key, contentType: contentType, body: body})
	return nil
}

func (fake *fakeObjects) PublicURL(key string) string {
	return fake.base + "/" + key
}

type failingTransport struct {
	t *testing.T
}

func (transport failingTransport) RoundTrip(request *http.Request) (*http.Response, error) {
	transport.t.Fatalf("unexpected request to %s", request.URL)
	return nil, errors.New("unreachable")
}

func jpegBytes() []byte {
	return append([]byte{0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 'J', 'F', 'I', 'F'}, make([]byte, 64)...)
}

func pngBytes() []byte {
	return append([]byte("\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"), make([]byte, 64)...)
}

func webpBytes() []byte {
	return append([]byte("RIFF\x24\x00\x00\x00WEBPVP8 "), make([]byte, 64)...)
}

func serveImage(t *testing.T, contentType string, body []byte) *httptest.Server {
	t.Helper()
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", contentType)
		_, _ = w.Write(body)
	}))
	t.Cleanup(server.Close)
	return server
}

func mirrorFor(objects ObjectStore, server *httptest.Server) *ImageMirror {
	return NewImageMirror(objects, server.Client().Transport)
}

func requireRejected(t *testing.T, err error) PictureRejectedError {
	t.Helper()
	var rejected PictureRejectedError
	if !errors.As(err, &rejected) {
		t.Fatalf("err = %v; want PictureRejectedError", err)
	}
	return rejected
}

var storedKeyPattern = regexp.MustCompile(`^articles/[0-9a-f-]{36}/[0-9a-f]{16}\.(jpg|png|webp)$`)

func TestMirrorStoresEachAllowedTypeUnderArticleKey(t *testing.T) {
	tests := []struct {
		name        string
		contentType string
		body        []byte
		wantExt     string
		wantType    ContentType
	}{
		{"jpeg", "image/jpeg", jpegBytes(), "jpg", ContentTypeJPEG},
		{"png", "image/png", pngBytes(), "png", ContentTypePNG},
		{"webp", "image/webp", webpBytes(), "webp", ContentTypeWebP},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			server := serveImage(t, tc.contentType, tc.body)
			objects := &fakeObjects{base: "https://cdn.test/bucket"}
			articleID := uuid.New()

			link, err := mirrorFor(objects, server).Mirror(context.Background(), articleID, server.URL+"/photo")
			if err != nil {
				t.Fatal(err)
			}
			if len(objects.puts) != 1 {
				t.Fatalf("puts = %d", len(objects.puts))
			}
			put := objects.puts[0]
			if !strings.HasPrefix(put.key, "articles/"+articleID.String()+"/") || !strings.HasSuffix(put.key, "."+tc.wantExt) || !storedKeyPattern.MatchString(put.key) {
				t.Fatalf("key = %q", put.key)
			}
			if put.contentType != tc.wantType || !bytes.Equal(put.body, tc.body) {
				t.Fatalf("stored %s with %d bytes", put.contentType, len(put.body))
			}
			if link != objects.PublicURL(put.key) {
				t.Fatalf("link = %q", link)
			}
		})
	}
}

func TestMirrorReturnsBucketPicturesWithoutFetching(t *testing.T) {
	objects := &fakeObjects{base: "https://cdn.test/bucket"}
	mirror := NewImageMirror(objects, failingTransport{t: t})
	link := "https://cdn.test/bucket/articles/x/abc.jpg"

	got, err := mirror.Mirror(context.Background(), uuid.New(), link)
	if err != nil || got != link || len(objects.puts) != 0 {
		t.Fatalf("got %q, %v, puts %d", got, err, len(objects.puts))
	}
}

func TestMirrorRefusesNonHTTPSWithoutFetching(t *testing.T) {
	objects := &fakeObjects{base: "https://cdn.test/bucket"}
	mirror := NewImageMirror(objects, failingTransport{t: t})

	_, err := mirror.Mirror(context.Background(), uuid.New(), "http://news.test/photo.jpg")
	requireRejected(t, err)
	if len(objects.puts) != 0 {
		t.Fatal("stored a picture from a non-https link")
	}
}

func TestMirrorRefusesRedirectToNonHTTPS(t *testing.T) {
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		http.Redirect(w, nil, "http://127.0.0.1:9/photo.jpg", http.StatusFound)
	}))
	t.Cleanup(server.Close)
	objects := &fakeObjects{base: "https://cdn.test/bucket"}

	_, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/go")
	requireRejected(t, err)
	if len(objects.puts) != 0 {
		t.Fatal("stored a picture reached through a non-https redirect")
	}
}

func TestMirrorRefusesPictureOverTheSizeCap(t *testing.T) {
	body := append(jpegBytes(), make([]byte, MaxMirroredImageBytes)...)
	server := serveImage(t, "image/jpeg", body)
	objects := &fakeObjects{base: "https://cdn.test/bucket"}

	_, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/big")
	if rejected := requireRejected(t, err); !strings.Contains(rejected.Reason, "10 MB") {
		t.Fatalf("reason = %q", rejected.Reason)
	}
	if len(objects.puts) != 0 {
		t.Fatal("stored an oversized picture")
	}
}

func TestMirrorAcceptsPictureExactlyAtTheSizeCap(t *testing.T) {
	body := append(jpegBytes(), make([]byte, MaxMirroredImageBytes-int64(len(jpegBytes())))...)
	server := serveImage(t, "image/jpeg", body)
	objects := &fakeObjects{base: "https://cdn.test/bucket"}

	if _, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/edge"); err != nil {
		t.Fatalf("err = %v", err)
	}
}

func TestMirrorRefusesWrongContentTypes(t *testing.T) {
	tests := []struct {
		name        string
		contentType string
		body        []byte
	}{
		{"html page", "text/html; charset=utf-8", []byte("<html>not a picture</html>")},
		{"gif header", "image/gif", jpegBytes()},
		{"svg header", "image/svg+xml", []byte("<svg></svg>")},
		{"header says png, bytes are jpeg", "image/png", jpegBytes()},
		{"header says jpeg, bytes are html", "image/jpeg", []byte("<html></html>")},
	}
	for _, tc := range tests {
		t.Run(tc.name, func(t *testing.T) {
			server := serveImage(t, tc.contentType, tc.body)
			objects := &fakeObjects{base: "https://cdn.test/bucket"}

			_, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/x")
			requireRejected(t, err)
			if len(objects.puts) != 0 {
				t.Fatal("stored a picture that failed the type check")
			}
		})
	}
}

func TestMirrorRefusesNonOKStatus(t *testing.T) {
	server := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		http.NotFound(w, nil)
	}))
	t.Cleanup(server.Close)
	objects := &fakeObjects{base: "https://cdn.test/bucket"}

	_, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/missing")
	requireRejected(t, err)
}

func TestMirrorRefusesWhenBucketIsNotHTTPS(t *testing.T) {
	server := serveImage(t, "image/jpeg", jpegBytes())
	objects := &fakeObjects{base: "http://cdn.test/bucket"}

	if _, err := mirrorFor(objects, server).Mirror(context.Background(), uuid.New(), server.URL+"/x"); err == nil {
		t.Fatal("expected an error when the public URL is not https")
	}
	if len(objects.puts) != 0 {
		t.Fatal("stored a picture behind a non-https public URL")
	}
}

func TestStoreUploadSniffsBytesAndIgnoresClaims(t *testing.T) {
	objects := &fakeObjects{base: "https://cdn.test/bucket"}
	mirror := NewImageMirror(objects, nil)
	articleID := uuid.New()

	if _, err := mirror.StoreUpload(context.Background(), articleID, []byte("%PDF-1.7 not a picture")); err == nil {
		t.Fatal("expected a PDF to be refused")
	} else {
		requireRejected(t, err)
	}
	link, err := mirror.StoreUpload(context.Background(), articleID, webpBytes())
	if err != nil {
		t.Fatal(err)
	}
	if len(objects.puts) != 1 || objects.puts[0].contentType != ContentTypeWebP || link != objects.PublicURL(objects.puts[0].key) {
		t.Fatalf("puts = %+v, link = %q", objects.puts, link)
	}
}

func TestStoreUploadRefusesOversizedPicture(t *testing.T) {
	objects := &fakeObjects{base: "https://cdn.test/bucket"}
	body := append(jpegBytes(), make([]byte, MaxMirroredImageBytes)...)

	_, err := NewImageMirror(objects, nil).StoreUpload(context.Background(), uuid.New(), body)
	requireRejected(t, err)
	if len(objects.puts) != 0 {
		t.Fatal("stored an oversized upload")
	}
}

func TestS3StorePutObjectSendsKeyAndContentType(t *testing.T) {
	var gotMethod, gotPath, gotType string
	var gotBody []byte
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotMethod, gotPath, gotType = r.Method, r.URL.Path, r.Header.Get("Content-Type")
		gotBody, _ = io.ReadAll(r.Body)
		w.WriteHeader(http.StatusOK)
	}))
	t.Cleanup(server.Close)

	config := Config{Endpoint: server.URL, Bucket: "realtalk-uploads", AccessKeyID: "k", SecretAccessKey: "s", Region: DefaultRegion, ForcePathStyle: true}
	store, err := NewS3Store(config, "https://api.test/api/v1/article-images")
	if err != nil {
		t.Fatal(err)
	}
	if err := store.PutObject(context.Background(), "articles/x/0123456789abcdef.jpg", ContentTypeJPEG, jpegBytes()); err != nil {
		t.Fatal(err)
	}
	if gotMethod != http.MethodPut || gotPath != "/realtalk-uploads/articles/x/0123456789abcdef.jpg" || gotType != "image/jpeg" || !bytes.Equal(gotBody, jpegBytes()) {
		t.Fatalf("method %s path %s type %s body %d", gotMethod, gotPath, gotType, len(gotBody))
	}
}

func TestS3StorePublicURLIsTheAPIPictureRoute(t *testing.T) {
	store, err := NewS3Store(Config{Endpoint: "https://t3.example.test", Bucket: "b", AccessKeyID: "k", SecretAccessKey: "s"}, "https://api.test/api/v1/article-images")
	if err != nil {
		t.Fatal(err)
	}
	if got := store.PublicURL("articles/x/0123456789abcdef.jpg"); got != "https://api.test/api/v1/article-images/x/0123456789abcdef.jpg" {
		t.Fatalf("PublicURL = %q", got)
	}
}

func TestImageStoreNeedsHTTPSBaseURL(t *testing.T) {
	t.Setenv("S3_ENDPOINT", "https://t3.example.test")
	t.Setenv("S3_BUCKET", "b")
	t.Setenv("S3_ACCESS_KEY_ID", "k")
	t.Setenv("S3_SECRET_ACCESS_KEY", "s")
	t.Setenv("SITE_URL", "")
	t.Setenv("BASE_URL", "http://api.test")
	if _, err := NewImageStoreFromEnv(); err == nil || !strings.Contains(err.Error(), "BASE_URL") {
		t.Fatalf("err = %v", err)
	}
}

func TestPictureLinksUseTheSiteAddressOverTheAPIAddress(t *testing.T) {
	env := map[string]string{"SITE_URL": "https://www.site.test/", "BASE_URL": "https://api.site.test"}
	base, err := pictureLinkBase(func(name string) string { return env[name] })
	if err != nil || base != "https://www.site.test" {
		t.Fatalf("base = %q, err = %v", base, err)
	}
}

func TestPictureLinksFallBackToTheAPIAddressWithoutASiteAddress(t *testing.T) {
	env := map[string]string{"BASE_URL": "https://api.site.test/"}
	base, err := pictureLinkBase(func(name string) string { return env[name] })
	if err != nil || base != "https://api.site.test" {
		t.Fatalf("base = %q, err = %v", base, err)
	}
}

func TestPictureLinksRejectAnInsecureSiteAddress(t *testing.T) {
	env := map[string]string{"SITE_URL": "http://www.site.test", "BASE_URL": "https://api.site.test"}
	if _, err := pictureLinkBase(func(name string) string { return env[name] }); err == nil || !strings.Contains(err.Error(), "SITE_URL") {
		t.Fatalf("err = %v", err)
	}
}

func TestPictureLinksNeedAnAddress(t *testing.T) {
	if _, err := pictureLinkBase(func(string) string { return "" }); err == nil || !strings.Contains(err.Error(), "SITE_URL") {
		t.Fatalf("err = %v", err)
	}
}
