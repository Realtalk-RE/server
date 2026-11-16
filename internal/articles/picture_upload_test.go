package articles

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"mime/multipart"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

type fakePictureStore struct {
	bodies []int
	err    error
}

func (fake *fakePictureStore) StoreUpload(_ context.Context, _ uuid.UUID, body []byte) (string, error) {
	fake.bodies = append(fake.bodies, len(body))
	if fake.err != nil {
		return "", fake.err
	}
	return "https://cdn.test/articles/x/stored.jpg", nil
}

func multipartImage(t *testing.T, field string, content []byte) (*bytes.Buffer, string) {
	t.Helper()
	var buffer bytes.Buffer
	writer := multipart.NewWriter(&buffer)
	part, err := writer.CreateFormFile(field, "photo.jpg")
	if err != nil {
		t.Fatal(err)
	}
	if _, err := part.Write(content); err != nil {
		t.Fatal(err)
	}
	if err := writer.Close(); err != nil {
		t.Fatal(err)
	}
	return &buffer, writer.FormDataContentType()
}

func servePictures(handler *HTTPHandler, user string, body *bytes.Buffer, contentType string) *httptest.ResponseRecorder {
	mux := http.NewServeMux()
	mux.HandleFunc("POST /api/v1/review/articles/images", handler.PictureUpload)
	request := httptest.NewRequest(http.MethodPost, "/api/v1/review/articles/images", body)
	request.Header.Set("Content-Type", contentType)
	request = request.WithContext(signedIn(request.Context(), user))
	response := httptest.NewRecorder()
	mux.ServeHTTP(response, request)
	return response
}

func newPictureHandler(store PictureStore) *HTTPHandler {
	directory := &fakeDirectory{emails: map[string][]string{"user_editor": {"editor@example.test"}}}
	handler := NewHTTPHandler(&fakeLister{})
	handler.EnableReview(&fakeReviewer{found: true}, NewEditors(ReviewConfig{EditorEmails: []string{"editor@example.test"}}, directory))
	if store != nil {
		handler.EnablePictures(store)
	}
	return handler
}

func TestPictureUploadReturnsPublicURL(t *testing.T) {
	store := &fakePictureStore{}
	body, contentType := multipartImage(t, "image", []byte("\xff\xd8\xff\xe0 jpeg bytes"))
	response := servePictures(newPictureHandler(store), "user_editor", body, contentType)

	if response.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", response.Code, response.Body.String())
	}
	var out struct {
		URL string `json:"url"`
	}
	if err := json.NewDecoder(response.Body).Decode(&out); err != nil {
		t.Fatal(err)
	}
	if out.URL != "https://cdn.test/articles/x/stored.jpg" {
		t.Fatalf("url = %q", out.URL)
	}
	if len(store.bodies) != 1 {
		t.Fatalf("store called %d times", len(store.bodies))
	}
}

func TestPictureUploadRoute(t *testing.T) {
	cases := []struct {
		name       string
		user       string
		field      string
		store      PictureStore
		wantStatus int
	}{
		{name: "non-editor is refused", user: "user_reader", field: "image", store: &fakePictureStore{}, wantStatus: http.StatusForbidden},
		{name: "no storage is unavailable", user: "user_editor", field: "image", store: nil, wantStatus: http.StatusServiceUnavailable},
		{name: "wrong field name", user: "user_editor", field: "file", store: &fakePictureStore{}, wantStatus: http.StatusBadRequest},
		{name: "rejected type from the uploader", user: "user_editor", field: "image", store: &fakePictureStore{err: uploads.PictureRejectedError{Reason: "the file's content is \"text/plain\""}}, wantStatus: http.StatusBadRequest},
		{name: "storage failure", user: "user_editor", field: "image", store: &fakePictureStore{err: errors.New("bucket unavailable")}, wantStatus: http.StatusInternalServerError},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			body, contentType := multipartImage(t, tc.field, []byte("\xff\xd8\xff\xe0 bytes"))
			response := servePictures(newPictureHandler(tc.store), tc.user, body, contentType)
			if response.Code != tc.wantStatus {
				t.Fatalf("status = %d, want %d: %s", response.Code, tc.wantStatus, response.Body.String())
			}
		})
	}
}

func TestPictureUploadRejectsOversizedPicture(t *testing.T) {
	store := &fakePictureStore{}
	body, contentType := multipartImage(t, "image", make([]byte, uploads.MaxMirroredImageBytes+1))
	response := servePictures(newPictureHandler(store), "user_editor", body, contentType)

	if response.Code != http.StatusRequestEntityTooLarge {
		t.Fatalf("status = %d: %s", response.Code, response.Body.String())
	}
	if len(store.bodies) != 0 {
		t.Fatalf("an oversized picture reached the uploader")
	}
}

func TestPictureUploadNeedsMultipartBody(t *testing.T) {
	response := servePictures(newPictureHandler(&fakePictureStore{}), "user_editor", bytes.NewBufferString(`{}`), "application/json")
	if response.Code != http.StatusBadRequest {
		t.Fatalf("status = %d", response.Code)
	}
}
