package notifications

import "context"

// T Y P E S --------------------------------------- //

// EmailSender sends a transactional email. Other domains depend on this
// capability (for example internal/payments' payment-confirmation email)
// rather than on Resend directly.
type EmailSender interface {
	SendEmail(ctx context.Context, to, subject, htmlBody string) error
}

// Config holds the settings needed to send email through Resend.
type Config struct {
	APIKey string
	From   string
}
