package uploads

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

func serveCreate(t *testing.T, body string, signedIn bool) *httptest.ResponseRecorder {
	t.Helper()
	request := httptest.NewRequest(http.MethodPost, "/api/v1/uploads", strings.NewReader(body))
	if signedIn {
		request = request.WithContext(accounts.WithUserID(context.Background(), testAccountID))
	}
	recorder := httptest.NewRecorder()
	NewHTTPHandler(newTestService(&stubPresigner{url: "https://bucket.example/signed"})).Create(recorder, request)
	return recorder
}

func TestCreateHandlerStatusCodes(t *testing.T) {
	cases := []struct {
		name     string
		body     string
		signedIn bool
		want     int
	}{
		{"signed out", `{"content_type":"image/png","size_bytes":10}`, false, http.StatusUnauthorized},
		{"malformed json", `{`, true, http.StatusBadRequest},
		{"unknown field", `{"content_type":"image/png","size_bytes":10,"key":"users/other/x.png"}`, true, http.StatusBadRequest},
		{"two json objects", `{"content_type":"image/png","size_bytes":10}{}`, true, http.StatusBadRequest},
		{"disallowed type", `{"content_type":"text/html","size_bytes":10}`, true, http.StatusBadRequest},
		{"valid", `{"content_type":"image/png","size_bytes":10}`, true, http.StatusCreated},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			if got := serveCreate(t, tc.body, tc.signedIn).Code; got != tc.want {
				t.Fatalf("status = %d; want %d", got, tc.want)
			}
		})
	}
}

func TestCreateHandlerReturnsUploadInstructions(t *testing.T) {
	recorder := serveCreate(t, `{"content_type":"image/png","size_bytes":10}`, true)
	if recorder.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("Cache-Control = %q", recorder.Header().Get("Cache-Control"))
	}
	var upload PresignedUpload
	if err := json.NewDecoder(recorder.Body).Decode(&upload); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if upload.Method != "PUT" || upload.URL == "" || !strings.HasPrefix(upload.Key, "users/"+testAccountID.String()+"/") {
		t.Fatalf("upload = %+v", upload)
	}
}
