package auth

import (
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

// Authenticator is HTTP middleware that authenticates bearer tokens.
type Authenticator struct {
	service *AuthService
}

// NewAuthenticator returns middleware backed by service.
func NewAuthenticator(service *AuthService) *Authenticator {
	return &Authenticator{service: service}
}

// Middleware verifies the Authorization bearer token, ensures the account row
// exists, and stores the internal account ID on the request context.
func (auth *Authenticator) Middleware(next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		accountID, err := auth.service.Authenticate(r.Context(), authorizationHeader(r))
		switch {
		case errors.Is(err, ErrUnauthenticated):
			// Warn, not Debug: a rejected authentication attempt is exactly
			// the signal an alert on repeated failures from one client would
			// watch for, and Debug-level logs are commonly dropped in
			// production.
			slog.Warn("Authentication rejected",
				"error", err,
				"method", r.Method,
				"path", r.URL.Path,
				"remote_addr", r.RemoteAddr,
			)
			writeError(w, http.StatusUnauthorized, "authentication required")
			return
		case err != nil:
			slog.Error("Authenticate request", "error", err)
			writeError(w, http.StatusInternalServerError, "could not authenticate request")
			return
		}

		next.ServeHTTP(w, r.WithContext(accounts.WithUserID(r.Context(), accountID)))
	})
}

// authorizationHeader returns the request's bearer token as an
// "Authorization" header value. Browsers cannot set custom headers on a
// WebSocket handshake, so a WebSocket upgrade falls back to the "token"
// query parameter instead of the header.
func authorizationHeader(r *http.Request) string {
	if header := r.Header.Get("Authorization"); header != "" {
		return header
	}
	if token := r.URL.Query().Get("token"); token != "" {
		return "Bearer " + token
	}
	return ""
}

func writeError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
