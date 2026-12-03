package ads

import (
	"context"
	"time"

	"github.com/google/uuid"
)

type Topic string

const (
	TopicNews     Topic = "news"
	TopicListings Topic = "listings"
	TopicForums   Topic = "forums"
)

type AdStatus string

const (
	StatusPending  AdStatus = "pending"
	StatusActive   AdStatus = "active"
	StatusPaused   AdStatus = "paused"
	StatusRejected AdStatus = "rejected"
)

type EventKind string

const (
	EventImpression EventKind = "impression"
	EventClick      EventKind = "click"
)

type Decision string

const (
	DecisionApprove Decision = "approve"
	DecisionReject  Decision = "reject"
)

const (
	PriceCentsPerView = 1
	MaxHeadlineLength = 60
	MaxBodyLength     = 120
	MaxCTALength      = 20
	MaxURLLength      = 2048
	MaxPendingAds     = 100
	MaxAccountAds     = 50
)

var TopUpAmountsCents = []int64{2500, 5000, 10000, 25000}

type Ad struct {
	ID        uuid.UUID
	AccountID uuid.UUID
	Headline  string
	Body      string
	CTA       string
	URL       string
	Topic     Topic
	Status    AdStatus
	CreatedAt time.Time
	Views     int64
	Clicks    int64
}

func (ad Ad) SpentCents() int64 { return ad.Views * PriceCentsPerView }

type NewAd struct {
	Headline string
	Body     string
	CTA      string
	URL      string
	Topic    Topic
}

type Dashboard struct {
	Ads          []Ad
	BalanceCents int64
}

type Store interface {
	CreateAd(ctx context.Context, ad Ad) error
	AdsForAccount(ctx context.Context, accountID uuid.UUID, limit int) ([]Ad, error)
	BalanceCents(ctx context.Context, accountID uuid.UUID) (int64, error)
	ChangeOwnStatus(ctx context.Context, accountID, adID uuid.UUID, from []AdStatus, to AdStatus) (bool, error)
	PendingAds(ctx context.Context, actor uuid.UUID, limit int) ([]Ad, error)
	Review(ctx context.Context, actor, adID uuid.UUID, to AdStatus) (bool, error)
	ServeAd(ctx context.Context, topic Topic, priceCentsPerView int64) (*Ad, error)
	RecordEvent(ctx context.Context, eventID, adID uuid.UUID, kind EventKind) error
	ActiveAdURL(ctx context.Context, adID uuid.UUID) (string, error)
	CreditTopUp(ctx context.Context, topUpID, accountID uuid.UUID, stripeSessionID string, amountCents int64) error
}

type TopUpCheckout interface {
	StartAdTopUp(ctx context.Context, accountID uuid.UUID, amountCents int64, returnBaseURL, idempotencyKey string) (string, error)
}

type ReviewerCheck interface {
	Allowed(ctx context.Context) bool
}
