package auth

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
	"time"

	clerk "github.com/clerk/clerk-sdk-go/v2"
	"github.com/clerk/clerk-sdk-go/v2/jwks"
	"github.com/clerk/clerk-sdk-go/v2/jwt"
	"github.com/clerk/clerk-sdk-go/v2/user"

	"github.com/BetterGuests/BetterGuests-Server/internal/forums"
)

// ClerkTokenVerifier verifies Clerk session tokens against Clerk's JSON Web
// Key Set. Verification is networkless after the first fetch: the SDK caches
// the key set and only re-fetches it when a token names an unknown key ID.
type ClerkTokenVerifier struct {
	jwksClient *jwks.Client
}

// ConfigFromEnv builds a ClerkConfig from environment variables.
func ConfigFromEnv() (ClerkConfig, error) {
	return configFromLookup(os.Getenv)
}

// configFromLookup does the real work of building a ClerkConfig, but takes a
// lookup function so tests can supply values without touching the environment.
func configFromLookup(lookup func(string) string) (ClerkConfig, error) {
	secretKey := strings.TrimSpace(lookup("CLERK_SECRET_KEY"))
	if secretKey == "" {
		return ClerkConfig{}, errors.New("CLERK_SECRET_KEY is required")
	}
	return ClerkConfig{SecretKey: secretKey}, nil
}

// NewClerkTokenVerifier builds a verifier from cfg. The secret key is scoped
// to a dedicated backend client instead of the SDK's package-level
// clerk.SetKey, so verification never depends on mutable global state.
func NewClerkTokenVerifier(cfg ClerkConfig) (*ClerkTokenVerifier, error) {
	if cfg.SecretKey == "" {
		return nil, errors.New("clerk secret key is required")
	}

	client := jwks.NewClient(&clerk.ClientConfig{
		BackendConfig: clerk.BackendConfig{Key: &cfg.SecretKey},
	})

	return &ClerkTokenVerifier{jwksClient: client}, nil
}

// VerifyIDToken verifies rawIDToken and returns the Clerk user ID it carries.
func (verifier *ClerkTokenVerifier) VerifyIDToken(ctx context.Context, rawIDToken string) (ClerkIdentity, error) {
	claims, err := jwt.Verify(ctx, &jwt.VerifyParams{
		Token:      rawIDToken,
		JWKSClient: verifier.jwksClient,
	})
	if err != nil {
		return ClerkIdentity{}, fmt.Errorf("verify clerk session token: %w", err)
	}
	return ClerkIdentity{UserID: claims.Subject}, nil
}

// ClerkEmailDirectory reads a Clerk user's email addresses from the Clerk
// Backend API. Only verified addresses are returned: an address someone
// typed into their profile but never confirmed proves nothing about them.
type ClerkEmailDirectory struct {
	users *user.Client
}

// NewClerkEmailDirectory builds a directory scoped to cfg's secret key, the
// same way NewClerkTokenVerifier avoids the SDK's package-level key.
func NewClerkEmailDirectory(cfg ClerkConfig) (*ClerkEmailDirectory, error) {
	if cfg.SecretKey == "" {
		return nil, errors.New("clerk secret key is required")
	}
	return &ClerkEmailDirectory{users: user.NewClient(&clerk.ClientConfig{
		BackendConfig: clerk.BackendConfig{Key: &cfg.SecretKey},
	})}, nil
}

// VerifiedEmails returns clerkUserID's verified email addresses, lowercased.
func (directory *ClerkEmailDirectory) VerifiedEmails(ctx context.Context, clerkUserID string) ([]string, error) {
	found, err := directory.users.Get(ctx, clerkUserID)
	if err != nil {
		return nil, fmt.Errorf("get clerk user: %w", err)
	}
	return verifiedEmails(found), nil
}

// Person returns what the forum needs to start a new member's profile: their
// verified emails, primary first, and their photo URL.
func (directory *ClerkEmailDirectory) Person(ctx context.Context, clerkUserID string) (forums.Person, error) {
	found, err := directory.users.Get(ctx, clerkUserID)
	if err != nil {
		return forums.Person{}, fmt.Errorf("get clerk user: %w", err)
	}
	person := forums.Person{VerifiedEmails: verifiedEmails(found)}
	if found.ImageURL != nil {
		person.ImageURL = *found.ImageURL
	}
	return person, nil
}

// verifiedEmails lists found's verified addresses, lowercased, with the
// primary address first.
func verifiedEmails(found *clerk.User) []string {
	var emails []string
	for _, address := range found.EmailAddresses {
		if address == nil || address.Verification == nil || address.Verification.Status != "verified" {
			continue
		}
		email := strings.ToLower(strings.TrimSpace(address.EmailAddress))
		if found.PrimaryEmailAddressID != nil && address.ID == *found.PrimaryEmailAddressID {
			emails = append([]string{email}, emails...)
		} else {
			emails = append(emails, email)
		}
	}
	return emails
}

var ErrInvalidAccessToken = errors.New("invalid oauth access token")

const (
	clerkAPIBaseURL         = "https://api.clerk.com/v1"
	maxOAuthVerifyBodyBytes = 1 << 16
)

type ClerkOAuthVerifier struct {
	secretKey string
	baseURL   string
	client    *http.Client
}

func NewClerkOAuthVerifier(cfg ClerkConfig) (*ClerkOAuthVerifier, error) {
	if cfg.SecretKey == "" {
		return nil, errors.New("clerk secret key is required")
	}
	return &ClerkOAuthVerifier{
		secretKey: cfg.SecretKey,
		baseURL:   clerkAPIBaseURL,
		client:    &http.Client{Timeout: 10 * time.Second},
	}, nil
}

type clerkAccessTokenVerification struct {
	Subject    string   `json:"subject"`
	Scopes     []string `json:"scopes"`
	Revoked    bool     `json:"revoked"`
	Expired    bool     `json:"expired"`
	Expiration *int64   `json:"expiration"`
}

func (verifier *ClerkOAuthVerifier) VerifyAccessToken(ctx context.Context, accessToken string) (OAuthIdentity, error) {
	payload, err := json.Marshal(map[string]string{"access_token": accessToken})
	if err != nil {
		return OAuthIdentity{}, fmt.Errorf("encode oauth verify request: %w", err)
	}
	request, err := http.NewRequestWithContext(ctx, http.MethodPost, verifier.baseURL+"/oauth_applications/access_tokens/verify", bytes.NewReader(payload))
	if err != nil {
		return OAuthIdentity{}, fmt.Errorf("build oauth verify request: %w", err)
	}
	request.Header.Set("Authorization", "Bearer "+verifier.secretKey)
	request.Header.Set("Content-Type", "application/json")

	response, err := verifier.client.Do(request)
	if err != nil {
		return OAuthIdentity{}, fmt.Errorf("call clerk oauth verify: %w", err)
	}
	defer func() { _ = response.Body.Close() }()

	switch {
	case response.StatusCode >= 400 && response.StatusCode < 500:
		return OAuthIdentity{}, ErrInvalidAccessToken
	case response.StatusCode != http.StatusOK:
		return OAuthIdentity{}, fmt.Errorf("clerk oauth verify answered %d", response.StatusCode)
	}

	var verification clerkAccessTokenVerification
	if err := json.NewDecoder(io.LimitReader(response.Body, maxOAuthVerifyBodyBytes)).Decode(&verification); err != nil {
		return OAuthIdentity{}, fmt.Errorf("decode clerk oauth verify: %w", err)
	}
	return identityFromVerification(verification)
}

func identityFromVerification(verification clerkAccessTokenVerification) (OAuthIdentity, error) {
	if verification.Revoked || verification.Expired || verification.Subject == "" {
		return OAuthIdentity{}, ErrInvalidAccessToken
	}
	identity := OAuthIdentity{ClerkUserID: verification.Subject, Scopes: verification.Scopes}
	if verification.Expiration != nil {
		identity.ExpiresAt = time.Unix(*verification.Expiration, 0)
	}
	return identity, nil
}
