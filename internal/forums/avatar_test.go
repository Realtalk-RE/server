package forums

import (
	"context"
	"errors"
	"testing"

	"github.com/google/uuid"
)

func TestValidDefaultAvatar(t *testing.T) {
	valid := []string{"avatar:0", "avatar:7", "avatar:1247"}
	invalid := []string{"", "avatar:", "avatar:1248", "avatar:-1", "avatar:007", "avatar:x", "avatar:12345", "Avatar:1"}
	for _, raw := range valid {
		if !validDefaultAvatar(raw) {
			t.Errorf("validDefaultAvatar(%q) = false", raw)
		}
	}
	for _, raw := range invalid {
		if validDefaultAvatar(raw) {
			t.Errorf("validDefaultAvatar(%q) = true", raw)
		}
	}
}

func TestIsPlaceholderPhoto(t *testing.T) {
	tests := map[string]bool{
		"https://img.clerk.com/eyJ0eXBlIjoiZGVmYXVsdCIsImlpZCI6Imluc18xIiwicmlkIjoidXNlcl8xIn0": true,
		"https://img.clerk.com/abc":                    false,
		"https://example.com/eyJ0eXBlIjoiZGVmYXVsdCJ9": false,
		"https://img.clerk.com/eyJ0eXBlIjoicHJveHkifQ": false,
		"": false,
	}
	for raw, want := range tests {
		if got := isPlaceholderPhoto(raw); got != want {
			t.Errorf("isPlaceholderPhoto(%q) = %v, want %v", raw, got, want)
		}
	}
}

func TestNewProfileWithoutPhotoGetsRandomDefaultAvatar(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store)
	service.pickAvatar = func(n int) int { return n - 1 }
	profile, err := service.Profile(context.Background(), uuid.New())
	if err != nil {
		t.Fatal(err)
	}
	if profile.AvatarURL != "avatar:1247" {
		t.Fatalf("avatar = %q, want avatar:1247", profile.AvatarURL)
	}
}

func TestNewProfileWithClerkPlaceholderGetsDefaultAvatar(t *testing.T) {
	store := &storeStub{}
	service := newTestService(store).WithPeople(peopleStub{person: Person{
		VerifiedEmails: []string{"dana@example.com"},
		ImageURL:       "https://img.clerk.com/eyJ0eXBlIjoiZGVmYXVsdCIsImlpZCI6Imluc18xIiwicmlkIjoidXNlcl8xIn0",
	}})
	service.pickAvatar = func(int) int { return 5 }
	profile, err := service.Profile(context.Background(), uuid.New())
	if err != nil {
		t.Fatal(err)
	}
	if profile.AvatarURL != "avatar:5" {
		t.Fatalf("avatar = %q, want avatar:5", profile.AvatarURL)
	}
}

func TestSaveProfileAcceptsDefaultAvatarAndRejectsOutOfRange(t *testing.T) {
	if _, err := validateProfileInput(uuid.New(), "dana", "avatar:300"); err != nil {
		t.Fatalf("default avatar rejected: %v", err)
	}
	if _, err := validateProfileInput(uuid.New(), "dana", "avatar:9999"); !errors.Is(err, ErrInvalidProfile) {
		t.Fatalf("error = %v, want ErrInvalidProfile", err)
	}
}
