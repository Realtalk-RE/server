package main

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

type stubPinger struct {
	err error
}

func (p stubPinger) Ping(context.Context) error {
	return p.err
}

func TestHealthIsIndependentOfDatabase(t *testing.T) {
	request := httptest.NewRequest(http.MethodGet, "/health", nil)
	response := httptest.NewRecorder()

	handler := routes(
		stubPinger{err: errors.New("database unavailable")},
		[]string{"http://localhost:3000"},
		nil,
		nil,
		nil,
		nil,
		nil,
	)

	handler.ServeHTTP(response, request)

	if response.Code != http.StatusOK {
		t.Fatalf("expected status 200, got %d", response.Code)
	}
}

func TestServerHasDefensiveTimeouts(t *testing.T) {
	server, err := createServer(http.NewServeMux())
	if err != nil {
		t.Fatalf("create server: %v", err)
	}

	if server.ReadHeaderTimeout != 5*time.Second {
		t.Fatalf("unexpected read-header timeout: %s", server.ReadHeaderTimeout)
	}
	if server.ReadTimeout != 15*time.Second {
		t.Fatalf("unexpected read timeout: %s", server.ReadTimeout)
	}
	if server.WriteTimeout != 30*time.Second {
		t.Fatalf("unexpected write timeout: %s", server.WriteTimeout)
	}
	if server.IdleTimeout != 60*time.Second {
		t.Fatalf("unexpected idle timeout: %s", server.IdleTimeout)
	}
	if server.MaxHeaderBytes != 1<<20 {
		t.Fatalf("unexpected maximum header size: %d", server.MaxHeaderBytes)
	}
}

func TestRoutesSetSecurityHeaders(t *testing.T) {
	request := httptest.NewRequest(http.MethodGet, "/health", nil)
	response := httptest.NewRecorder()

	routes(stubPinger{}, []string{"http://localhost:3000"}, nil, nil, nil, nil, nil).ServeHTTP(response, request)

	if response.Header().Get("X-Content-Type-Options") != "nosniff" {
		t.Fatal("expected routes() to set baseline security headers")
	}
}

func TestRoutesRejectForwardedPlainHTTP(t *testing.T) {
	request := httptest.NewRequest(http.MethodGet, "/health", nil)
	request.Header.Set("X-Forwarded-Proto", "http")
	response := httptest.NewRecorder()

	routes(stubPinger{}, []string{"http://localhost:3000"}, nil, nil, nil, nil, nil).ServeHTTP(response, request)

	if response.Code != http.StatusBadRequest {
		t.Fatalf("expected a request forwarded over plain HTTP to be rejected, got %d", response.Code)
	}
}

func TestRoutesRateLimitPerClient(t *testing.T) {
	handler := routes(stubPinger{}, []string{"http://localhost:3000"}, nil, nil, nil, nil, nil)

	for i := 0; i < 60; i++ {
		request := httptest.NewRequest(http.MethodGet, "/health", nil)
		request.RemoteAddr = "203.0.113.9:1234"
		response := httptest.NewRecorder()
		handler.ServeHTTP(response, request)
		if response.Code != http.StatusOK {
			t.Fatalf("request %d: expected 200 within the limit, got %d", i, response.Code)
		}
	}

	request := httptest.NewRequest(http.MethodGet, "/health", nil)
	request.RemoteAddr = "203.0.113.9:1234"
	response := httptest.NewRecorder()
	handler.ServeHTTP(response, request)

	if response.Code != http.StatusTooManyRequests {
		t.Fatalf("expected the request past the limit to be rejected, got %d", response.Code)
	}
}

func TestReadinessChecksDatabase(t *testing.T) {
	tests := []struct {
		name       string
		pingError  error
		wantStatus int
	}{
		{name: "ready", wantStatus: http.StatusOK},
		{
			name:       "database unavailable",
			pingError:  errors.New("unavailable"),
			wantStatus: http.StatusServiceUnavailable,
		},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			request := httptest.NewRequest(http.MethodGet, "/ready", nil)
			response := httptest.NewRecorder()

			handler := routes(
				stubPinger{err: test.pingError},
				[]string{"http://localhost:3000"},
				nil,
				nil,
				nil,
				nil,
				nil,
			)

			handler.ServeHTTP(response, request)

			if response.Code != test.wantStatus {
				t.Fatalf(
					"expected status %d, got %d",
					test.wantStatus,
					response.Code,
				)
			}
		})
	}
}

const rateLimitedClient = "203.0.113.9:1234"

func rateLimitHandler() http.Handler {
	ok := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { w.WriteHeader(http.StatusOK) })
	return routes(stubPinger{}, []string{"http://localhost:3000"}, nil, nil, nil, nil, nil, ok)
}

func statusFor(handler http.Handler, method, target string) int {
	request := httptest.NewRequest(method, target, nil)
	request.RemoteAddr = rateLimitedClient
	response := httptest.NewRecorder()
	handler.ServeHTTP(response, request)
	return response.Code
}

func exhaust(t *testing.T, handler http.Handler, method, target string, limit int) {
	t.Helper()
	for i := 0; i < limit; i++ {
		if code := statusFor(handler, method, target); code != http.StatusOK {
			t.Fatalf("%s %s request %d: expected 200 within the limit, got %d", method, target, i+1, code)
		}
	}
	if code := statusFor(handler, method, target); code != http.StatusTooManyRequests {
		t.Fatalf("%s %s request %d: expected 429, got %d", method, target, limit+1, code)
	}
}

func TestRoutesArticleImagesDoNotSpendTheAPILimit(t *testing.T) {
	handler := rateLimitHandler()
	for i := 0; i < 200; i++ {
		if code := statusFor(handler, http.MethodGet, "/api/v1/article-images/story/picture.jpg"); code != http.StatusOK {
			t.Fatalf("image request %d: got %d", i+1, code)
		}
	}

	exhaust(t, handler, http.MethodGet, "/api/v1/listings", 60)
}

func TestRoutesArticleImagesHaveTheirOwnLimit(t *testing.T) {
	exhaust(t, rateLimitHandler(), http.MethodGet, "/api/v1/article-images/story/picture.jpg", 600)
}

func TestRoutesArticleImageHeadAndGetShareTheImageLimit(t *testing.T) {
	handler := rateLimitHandler()
	exhaust(t, handler, http.MethodHead, "/api/v1/article-images/story/picture.jpg", 600)

	if code := statusFor(handler, http.MethodGet, "/api/v1/article-images/story/other.jpg"); code != http.StatusTooManyRequests {
		t.Fatalf("GET after HEAD exhausted the image limit: got %d", code)
	}
}

func TestRoutesExhaustedAPILimitStillServesArticleImages(t *testing.T) {
	handler := rateLimitHandler()
	exhaust(t, handler, http.MethodGet, "/api/v1/listings", 60)

	if code := statusFor(handler, http.MethodGet, "/api/v1/article-images/story/picture.jpg"); code != http.StatusOK {
		t.Fatalf("image after the API limit: got %d", code)
	}
}

func TestRoutesOnlyArticleImageReadsUseTheImageLimit(t *testing.T) {
	cases := map[string]struct{ method, target string }{
		"write to an image path":       {http.MethodPost, "/api/v1/article-images/story/picture.jpg"},
		"delete of an image path":      {http.MethodDelete, "/api/v1/article-images/story/picture.jpg"},
		"preflight of an image path":   {http.MethodOptions, "/api/v1/article-images/story/picture.jpg"},
		"prefix without a slash":       {http.MethodGet, "/api/v1/article-images"},
		"longer segment":               {http.MethodGet, "/api/v1/article-images-admin/picture.jpg"},
		"dot segments leave images":    {http.MethodGet, "/api/v1/article-images/../listings"},
		"encoded slash after prefix":   {http.MethodGet, "/api/v1/article-images%2Fpicture.jpg"},
		"image path only in the query": {http.MethodGet, "/api/v1/listings?from=/api/v1/article-images/a.jpg"},
	}
	for name, test := range cases {
		t.Run(name, func(t *testing.T) {
			handler := rateLimitHandler()
			for i := 0; i < 60; i++ {
				statusFor(handler, test.method, test.target)
			}
			if code := statusFor(handler, test.method, test.target); code != http.StatusTooManyRequests {
				t.Fatalf("request 61: expected 429, got %d", code)
			}
		})
	}
}
