package auth

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func TestConfigFromLookupRequiresClerkSecretKey(t *testing.T) {
	tests := []struct {
		name    string
		values  map[string]string
		wantErr bool
	}{
		{
			name:   "valid secret key",
			values: map[string]string{"CLERK_SECRET_KEY": "sk_test_abc123"},
		},
		{
			name:   "secret key with surrounding whitespace",
			values: map[string]string{"CLERK_SECRET_KEY": "  sk_test_abc123  "},
		},
		{
			name:    "missing secret key",
			values:  map[string]string{},
			wantErr: true,
		},
		{
			name:    "blank secret key",
			values:  map[string]string{"CLERK_SECRET_KEY": "   "},
			wantErr: true,
		},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			cfg, err := configFromLookup(func(key string) string {
				return test.values[key]
			})
			if test.wantErr {
				if err == nil {
					t.Fatal("expected an error")
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if cfg.SecretKey != "sk_test_abc123" {
				t.Fatalf("unexpected secret key: %q", cfg.SecretKey)
			}
		})
	}
}

func TestNewClerkTokenVerifierRequiresSecretKey(t *testing.T) {
	if _, err := NewClerkTokenVerifier(ClerkConfig{}); err == nil {
		t.Fatal("expected an error for an empty secret key")
	}
}

func TestClerkOAuthVerifierReadsTheTokenOwner(t *testing.T) {
	expiration := time.Date(2026, 12, 1, 0, 0, 0, 0, time.UTC).Unix()
	tests := []struct {
		name       string
		status     int
		body       string
		want       OAuthIdentity
		wantErr    error
		wantAnyErr bool
	}{
		{
			name:   "active token",
			status: http.StatusOK,
			body:   fmt.Sprintf(`{"subject":"user_123","scopes":["email"],"revoked":false,"expired":false,"expiration":%d}`, expiration),
			want:   OAuthIdentity{ClerkUserID: "user_123", Scopes: []string{"email"}, ExpiresAt: time.Unix(expiration, 0)},
		},
		{
			name:   "active token without an expiration",
			status: http.StatusOK,
			body:   `{"subject":"user_123","revoked":false,"expired":false}`,
			want:   OAuthIdentity{ClerkUserID: "user_123"},
		},
		{name: "revoked token", status: http.StatusOK, body: `{"subject":"user_123","revoked":true}`, wantErr: ErrInvalidAccessToken},
		{name: "expired token", status: http.StatusOK, body: `{"subject":"user_123","expired":true}`, wantErr: ErrInvalidAccessToken},
		{name: "token with no owner", status: http.StatusOK, body: `{"subject":""}`, wantErr: ErrInvalidAccessToken},
		{name: "unknown token", status: http.StatusNotFound, body: `{"errors":[]}`, wantErr: ErrInvalidAccessToken},
		{name: "clerk outage is not an invalid token", status: http.StatusBadGateway, body: ``, wantAnyErr: true},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			var gotAuth, gotToken string
			clerkAPI := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.Method != http.MethodPost || r.URL.Path != "/oauth_applications/access_tokens/verify" {
					t.Errorf("request = %s %s", r.Method, r.URL.Path)
				}
				gotAuth = r.Header.Get("Authorization")
				var body struct {
					AccessToken string `json:"access_token"`
				}
				_ = json.NewDecoder(r.Body).Decode(&body)
				gotToken = body.AccessToken
				w.WriteHeader(test.status)
				_, _ = w.Write([]byte(test.body))
			}))
			defer clerkAPI.Close()

			verifier, err := NewClerkOAuthVerifier(ClerkConfig{SecretKey: "sk_test_secret"})
			if err != nil {
				t.Fatal(err)
			}
			verifier.baseURL = clerkAPI.URL

			got, err := verifier.VerifyAccessToken(context.Background(), "oat_abc")
			if gotAuth != "Bearer sk_test_secret" || gotToken != "oat_abc" {
				t.Fatalf("sent auth %q token %q", gotAuth, gotToken)
			}
			switch {
			case test.wantErr != nil:
				if !errors.Is(err, test.wantErr) {
					t.Fatalf("err = %v, want %v", err, test.wantErr)
				}
			case test.wantAnyErr:
				if err == nil || errors.Is(err, ErrInvalidAccessToken) {
					t.Fatalf("err = %v, want a server error that isn't ErrInvalidAccessToken", err)
				}
			default:
				if err != nil {
					t.Fatal(err)
				}
				if got.ClerkUserID != test.want.ClerkUserID || !got.ExpiresAt.Equal(test.want.ExpiresAt) || strings.Join(got.Scopes, ",") != strings.Join(test.want.Scopes, ",") {
					t.Fatalf("identity = %+v, want %+v", got, test.want)
				}
			}
		})
	}
}
