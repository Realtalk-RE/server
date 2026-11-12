package notifications

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestConfigFromLookupRequiresAllSettings(t *testing.T) {
	tests := []struct {
		name    string
		values  map[string]string
		wantErr bool
	}{
		{name: "complete", values: map[string]string{"RESEND_API_KEY": "re_123", "RESEND_FROM_ADDRESS": "hello@realtalk.test"}},
		{name: "missing api key", values: map[string]string{"RESEND_FROM_ADDRESS": "hello@realtalk.test"}, wantErr: true},
		{name: "missing from address", values: map[string]string{"RESEND_API_KEY": "re_123"}, wantErr: true},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			_, err := configFromLookup(func(key string) string { return test.values[key] })
			if test.wantErr && err == nil {
				t.Fatal("expected an error")
			}
			if !test.wantErr && err != nil {
				t.Fatal(err)
			}
		})
	}
}

func TestResendEmailSenderSendsExpectedRequest(t *testing.T) {
	var gotAuth string
	var gotBody sendEmailRequest

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotAuth = r.Header.Get("Authorization")
		_ = json.NewDecoder(r.Body).Decode(&gotBody)
		w.WriteHeader(http.StatusOK)
	}))
	defer server.Close()

	sender := NewResendEmailSender(Config{APIKey: "re_123", From: "hello@realtalk.test"})
	sender.endpoint = server.URL

	if err := sender.SendEmail(context.Background(), "buyer@example.com", "Payment received", "<p>Thanks</p>"); err != nil {
		t.Fatal(err)
	}

	if gotAuth != "Bearer re_123" {
		t.Fatalf("unexpected Authorization header: %q", gotAuth)
	}
	if gotBody.From != "hello@realtalk.test" || gotBody.Subject != "Payment received" {
		t.Fatalf("unexpected request body: %+v", gotBody)
	}
}

func TestResendEmailSenderReturnsErrorOnFailureStatus(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
	}))
	defer server.Close()

	sender := NewResendEmailSender(Config{APIKey: "re_123", From: "hello@realtalk.test"})
	sender.endpoint = server.URL

	if err := sender.SendEmail(context.Background(), "buyer@example.com", "Subject", "<p>Body</p>"); err == nil {
		t.Fatal("expected an error for a non-2xx response")
	}
}
