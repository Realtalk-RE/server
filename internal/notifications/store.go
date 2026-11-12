package notifications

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
)

// resendEndpoint is Resend's REST API for sending a single email.
const resendEndpoint = "https://api.resend.com/emails"

// requestTimeout bounds how long a single send is allowed to take.
const requestTimeout = 10 * time.Second

// ConfigFromEnv builds a Config from environment variables.
func ConfigFromEnv() (Config, error) {
	return configFromLookup(os.Getenv)
}

func configFromLookup(lookup func(string) string) (Config, error) {
	apiKey := strings.TrimSpace(lookup("RESEND_API_KEY"))
	if apiKey == "" {
		return Config{}, errors.New("RESEND_API_KEY is required")
	}
	from := strings.TrimSpace(lookup("RESEND_FROM_ADDRESS"))
	if from == "" {
		return Config{}, errors.New("RESEND_FROM_ADDRESS is required")
	}
	return Config{APIKey: apiKey, From: from}, nil
}

// ResendEmailSender sends email through Resend's REST API.
type ResendEmailSender struct {
	apiKey     string
	from       string
	endpoint   string
	httpClient *http.Client
}

// NewResendEmailSender returns an email sender backed by cfg.
func NewResendEmailSender(cfg Config) *ResendEmailSender {
	return &ResendEmailSender{
		apiKey:     cfg.APIKey,
		from:       cfg.From,
		endpoint:   resendEndpoint,
		httpClient: &http.Client{Timeout: requestTimeout},
	}
}

type sendEmailRequest struct {
	From    string   `json:"from"`
	To      []string `json:"to"`
	Subject string   `json:"subject"`
	HTML    string   `json:"html"`
}

// SendEmail sends a single HTML email to to.
func (sender *ResendEmailSender) SendEmail(ctx context.Context, to, subject, htmlBody string) error {
	body, err := json.Marshal(sendEmailRequest{From: sender.from, To: []string{to}, Subject: subject, HTML: htmlBody})
	if err != nil {
		return fmt.Errorf("encode resend request: %w", err)
	}

	request, err := http.NewRequestWithContext(ctx, http.MethodPost, sender.endpoint, bytes.NewReader(body))
	if err != nil {
		return fmt.Errorf("build resend request: %w", err)
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Authorization", "Bearer "+sender.apiKey)

	response, err := sender.httpClient.Do(request)
	if err != nil {
		return fmt.Errorf("send resend request: %w", err)
	}
	defer response.Body.Close()

	if response.StatusCode >= 300 {
		responseBody, _ := io.ReadAll(io.LimitReader(response.Body, 4096))
		return fmt.Errorf("resend request failed with status %d: %s", response.StatusCode, responseBody)
	}
	return nil
}
