package accounts

import (
	"context"
	"errors"

	"github.com/google/uuid"
)

// ErrInvalidClerkUserID is returned when an empty Clerk user ID reaches the
// account mapping.
var ErrInvalidClerkUserID = errors.New("clerk user ID is required")

// clerkNamespace fixes the UUID namespace used to derive account IDs from
// Clerk user IDs. It must never change: a different namespace would orphan
// every account created before the change.
var clerkNamespace = uuid.MustParse("9d6e4b8a-7c1f-4a3d-9e2b-5f6a7b8c9d0e")

// AccountService owns the account use cases.
type AccountService struct {
	store AccountStore
}

// NewAccountService returns an account service backed by store.
func NewAccountService(store AccountStore) *AccountService {
	return &AccountService{store: store}
}

// EnsureAccount returns the stable account ID for a verified Clerk user ID and
// creates the matching row if it does not exist yet.
func (service *AccountService) EnsureAccount(ctx context.Context, clerkUserID string) (uuid.UUID, error) {
	account := Account{ID: DeterministicID(clerkUserID), ClerkUserID: clerkUserID}
	if account.ID == uuid.Nil {
		return uuid.Nil, ErrInvalidClerkUserID
	}
	if err := service.store.Ensure(ctx, account); err != nil {
		return uuid.Nil, err
	}
	return account.ID, nil
}

// DeterministicID maps a verified Clerk user ID to a stable internal account
// ID. Deriving the ID instead of generating a random one lets a request
// resolve the account with the existing id-based row-level-security
// policies, without a second lookup path keyed on clerk_user_id.
func DeterministicID(clerkUserID string) uuid.UUID {
	if clerkUserID == "" {
		return uuid.Nil
	}
	return uuid.NewSHA1(clerkNamespace, []byte(clerkUserID))
}

type userIDKey struct{}

// WithUserID returns a copy of ctx carrying the authenticated account ID.
func WithUserID(ctx context.Context, userID uuid.UUID) context.Context {
	return context.WithValue(ctx, userIDKey{}, userID)
}

// UserID returns the authenticated account ID stored in ctx. The second result
// is false when the request has no authenticated identity.
func UserID(ctx context.Context) (uuid.UUID, bool) {
	userID, ok := ctx.Value(userIDKey{}).(uuid.UUID)
	return userID, ok && userID != uuid.Nil
}

type clerkUserIDKey struct{}

// WithClerkUserID returns a copy of ctx carrying the verified Clerk user ID
// the account was resolved from. Most handlers only need UserID; this is for
// the few that ask Clerk about the person (their verified email addresses).
func WithClerkUserID(ctx context.Context, clerkUserID string) context.Context {
	return context.WithValue(ctx, clerkUserIDKey{}, clerkUserID)
}

// ClerkUserID returns the verified Clerk user ID stored in ctx, or false.
func ClerkUserID(ctx context.Context) (string, bool) {
	clerkUserID, ok := ctx.Value(clerkUserIDKey{}).(string)
	return clerkUserID, ok && clerkUserID != ""
}
