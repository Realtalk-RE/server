package payments

import (
	"net/http/httptest"
	"testing"
)

func TestReturnOriginOnlyTrustsAllowedOrigins(t *testing.T) {
	handler := NewHTTPHandler(nil, "", []string{"http://localhost:5173/", "https://realtalkrealestate.com"})

	tests := []struct {
		name    string
		origin  string
		referer string
		want    string
	}{
		{name: "allowed origin", origin: "https://realtalkrealestate.com", want: "https://realtalkrealestate.com"},
		{name: "allowed origin with trailing slash in config", origin: "http://localhost:5173", want: "http://localhost:5173"},
		{name: "referer fallback", referer: "https://realtalkrealestate.com/membership?x=1", want: "https://realtalkrealestate.com"},
		{name: "unknown origin falls back to public web origin", origin: "https://evil.example", want: "https://realtalkrealestate.com"},
		{name: "unknown referer falls back to public web origin", referer: "https://evil.example/membership", want: "https://realtalkrealestate.com"},
		{name: "no headers falls back to public web origin", want: "https://realtalkrealestate.com"},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			request := httptest.NewRequest("POST", "/api/v1/checkout-sessions", nil)
			if test.origin != "" {
				request.Header.Set("Origin", test.origin)
			}
			if test.referer != "" {
				request.Header.Set("Referer", test.referer)
			}
			if got := handler.returnOrigin(request); got != test.want {
				t.Fatalf("returnOrigin() = %q, want %q", got, test.want)
			}
		})
	}
}

func TestDefaultWebOriginWithOnlyLocalOrigins(t *testing.T) {
	if got := defaultWebOrigin([]string{"http://localhost:5173/", "http://localhost:4173"}); got != "http://localhost:5173" {
		t.Fatalf("defaultWebOrigin() = %q, want %q", got, "http://localhost:5173")
	}
	if got := defaultWebOrigin(nil); got != "" {
		t.Fatalf("defaultWebOrigin(nil) = %q, want empty", got)
	}
}
