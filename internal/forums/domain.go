package forums

import (
	"context"
	"time"

	"github.com/google/uuid"
)

// T Y P E S --------------------------------------- //

// Category is the forum a top-level post belongs to. The set matches the
// web app's CategoryTabs (minus its "all" filter).
type Category string

const (
	CategorySingleFamily Category = "single-family"
	CategoryMultifamily  Category = "multifamily"
	CategoryShortTerm    Category = "short-term"
	CategoryFixers       Category = "fixers"
	CategoryLand         Category = "land"
)

// Sentiment is a post's Bull / Bear call. Empty means none.
type Sentiment string

const (
	SentimentNone Sentiment = ""
	SentimentUp   Sentiment = "up"
	SentimentDown Sentiment = "down"
)

// ReactionKind is the one reaction an account has on a post. Changing a
// reaction replaces its kind; there is never more than one per account.
type ReactionKind string

const (
	ReactionLike ReactionKind = "like"
	ReactionBull ReactionKind = "bull"
	ReactionBear ReactionKind = "bear"
)

// ArticleSort orders an article's discussion: Top by engagement, Latest
// newest first.
type ArticleSort string

const (
	ArticleSortTop    ArticleSort = "top"
	ArticleSortLatest ArticleSort = "latest"
)

// EmbedKind selects which attachment a post carries.
type EmbedKind string

const (
	EmbedProperty    EmbedKind = "property"
	EmbedCalculation EmbedKind = "calculation"
)

// Profile is the public face of an account in the forum.
// Person is what the forum needs from the identity provider to give a new
// member a starting profile: their verified emails and their photo.
type Person struct {
	VerifiedEmails []string
	ImageURL       string
}

// PersonDirectory looks up a Clerk user. auth.ClerkEmailDirectory satisfies it.
type PersonDirectory interface {
	Person(ctx context.Context, clerkUserID string) (Person, error)
}

type Profile struct {
	AccountID   uuid.UUID
	Handle      string
	AvatarURL   string
	DisplayName string
	Bio         string
	Location    string

	BannerVersion int64
}

type Banner struct {
	ContentType string
	Image       []byte
	UpdatedAt   time.Time
}

const MaxBannerBytes = 1 << 20

type ProfileInput struct {
	Handle      string
	AvatarURL   string
	DisplayName *string
	Bio         *string
	Location    *string
}

const (
	MaxDisplayNameRunes = 50
	MaxBioRunes         = 160
	MaxLocationRunes    = 40
)

// PropertyEmbed is a snapshot of a listing attached to a post, in the shape
// the design system's PropertyCard renders. It is a snapshot rather than a
// reference so a post keeps saying what it said when the listing changes.
type PropertyEmbed struct {
	ListingID     string  `json:"listing_id"`
	Image         string  `json:"image"`
	ImageAlt      string  `json:"image_alt"`
	Near          string  `json:"near"`
	Price         float64 `json:"price"`
	OriginalPrice float64 `json:"original_price"`
	Specs         string  `json:"specs"`
	Rent          float64 `json:"rent"`
	Costs         float64 `json:"costs"`
	CashFlow      float64 `json:"cash_flow"`
	Caption       string  `json:"caption"`
	Date          string  `json:"date"`
}

// CalculationEmbed is the cash-flow calculator's inputs, exactly as the
// calculator form takes them. Only inputs are stored: every client derives
// the result with the same cashFlow math, so a posted calculation can never
// show numbers that disagree with its own inputs. An empty Tax or Ins means
// "estimate it", as on the form.
type CalculationEmbed struct {
	Price string `json:"price"`
	Down  string `json:"down"`
	Rate  string `json:"rate"`
	Rent  string `json:"rent"`
	Tax   string `json:"tax"`
	Ins   string `json:"ins"`
}

// Embed is the optional attachment on a post: exactly one of Property or
// Calculation, matching Kind.
type Embed struct {
	Kind        EmbedKind         `json:"kind"`
	Property    *PropertyEmbed    `json:"property,omitempty"`
	Calculation *CalculationEmbed `json:"calculation,omitempty"`
}

// NewPoll is the poll part of a post being composed.
type NewPoll struct {
	Options  []string
	Duration time.Duration
}

// NewPost is what the composer submits: the first post, an optional poll
// and embed on it, and any further posts added with "Add to thread".
type NewPost struct {
	Category  Category
	CityLabel string
	Sentiment Sentiment
	Body      string
	Embed     *Embed
	Poll      *NewPoll
	Thread    []string
}

// PostEdit is an author's change to their own post.
type PostEdit struct {
	Body      string
	Sentiment Sentiment
}

// PostRecord is one row to insert into app.posts.
type PostRecord struct {
	ID        uuid.UUID
	AuthorID  uuid.UUID
	ParentID  *uuid.UUID
	ArticleID *uuid.UUID // set for a take on a story; Category is then empty
	EpisodeID *string
	Category  Category
	CityLabel string
	Sentiment Sentiment
	Body      string
	Embed     *Embed
	CreatedAt time.Time
}

// PollRecord is a poll and its options to insert alongside a post.
type PollRecord struct {
	ID       uuid.UUID
	PostID   uuid.UUID
	AuthorID uuid.UUID
	EndsAt   time.Time
	Options  []PollOptionRecord
}

// PollOptionRecord is one option row of a PollRecord.
type PollOptionRecord struct {
	ID       uuid.UUID
	Position int
	Label    string
}

// PollOption is a poll option with its current vote count.
type PollOption struct {
	ID    uuid.UUID
	Label string
	Votes int
}

// Poll is a post's poll as a viewer sees it.
type Poll struct {
	ID      uuid.UUID
	EndsAt  time.Time
	Options []PollOption
	MyVote  uuid.UUID // uuid.Nil when the viewer hasn't voted
}

// ReactionCounts is how many of each reaction kind a post has.
type ReactionCounts struct {
	Like int
	Bull int
	Bear int
}

// Post is a post as a viewer sees it: content, author, counts and the
// viewer's own reaction, repost and vote.
type Post struct {
	ID         uuid.UUID
	AuthorID   uuid.UUID
	ParentID   uuid.UUID // uuid.Nil for a top-level post
	ArticleID  uuid.UUID // uuid.Nil for a forum post
	EpisodeID  string
	Handle     string
	AvatarURL  string
	Category   Category
	CityLabel  string
	Sentiment  Sentiment
	Body       string
	Embed      *Embed
	CreatedAt  time.Time
	UpdatedAt  time.Time
	Reactions  ReactionCounts
	Replies    int
	Reposts    int
	Shares     int
	Views      int
	MyReaction ReactionKind // empty when the viewer hasn't reacted
	Reposted   bool
	Poll       *Poll
}

// FeedQuery selects top-level posts for the feed. An empty Category means
// every forum.
type FeedQuery struct {
	Category Category
	Author   string
	Tab      ProfileTab
	Limit    int
}

type ProfileTab string

const (
	ProfileTabPosts    ProfileTab = "posts"
	ProfileTabReplies  ProfileTab = "replies"
	ProfileTabArticles ProfileTab = "articles"
)

// ArticlePostsQuery selects the top-level takes on one article. Offset
// pages through them for "Show more replies".
type ArticlePostsQuery struct {
	ArticleID uuid.UUID
	Sort      ArticleSort
	Limit     int
	Offset    int
}

type EpisodePostsQuery struct {
	EpisodeID string
	Sort      ArticleSort
	Limit     int
	Offset    int
}

type PublicProfile struct {
	Handle      string
	AvatarURL   string
	DisplayName string
	Bio         string
	Location    string
	JoinedAt    time.Time
	Posts       int

	BannerVersion int64
}

// ForumStore persists forum content. Every write takes the acting account
// and is scoped to it, both here and by row-level security.
type ForumStore interface {
	GetProfile(ctx context.Context, accountID uuid.UUID) (Profile, error)
	GetPublicProfile(ctx context.Context, handle string) (PublicProfile, error)
	SetBanner(ctx context.Context, actor uuid.UUID, banner Banner) error
	DeleteBanner(ctx context.Context, actor uuid.UUID) error
	GetBanner(ctx context.Context, handle string) (Banner, error)
	UpsertProfile(ctx context.Context, profile Profile) error
	// CreateProfile inserts profile if the account has none yet and leaves an
	// existing one untouched. A handle another account holds returns
	// ErrHandleTaken.
	CreateProfile(ctx context.Context, profile Profile) error
	CreatePosts(ctx context.Context, actor uuid.UUID, posts []PostRecord, poll *PollRecord) error
	GetPost(ctx context.Context, viewer uuid.UUID, postID uuid.UUID) (Post, error)
	ListFeed(ctx context.Context, viewer uuid.UUID, query FeedQuery) ([]Post, error)
	ListReplies(ctx context.Context, viewer uuid.UUID, parentID uuid.UUID, limit int) ([]Post, error)
	ListArticlePosts(ctx context.Context, viewer uuid.UUID, query ArticlePostsQuery) ([]Post, error)
	ListEpisodePosts(ctx context.Context, viewer uuid.UUID, query EpisodePostsQuery) ([]Post, error)
	UpdatePost(ctx context.Context, actor uuid.UUID, postID uuid.UUID, edit PostEdit, at time.Time) error
	DeletePost(ctx context.Context, actor uuid.UUID, postID uuid.UUID) error
	SetReaction(ctx context.Context, actor uuid.UUID, reactionID uuid.UUID, postID uuid.UUID, kind ReactionKind) error
	DeleteReaction(ctx context.Context, actor uuid.UUID, postID uuid.UUID) error
	AddRepost(ctx context.Context, actor uuid.UUID, repostID uuid.UUID, postID uuid.UUID) error
	DeleteRepost(ctx context.Context, actor uuid.UUID, postID uuid.UUID) error
	AddShare(ctx context.Context, actor uuid.UUID, shareID uuid.UUID, postID uuid.UUID) error
	AddView(ctx context.Context, viewer uuid.UUID, postID uuid.UUID, viewerKey string) error
	SetVote(ctx context.Context, actor uuid.UUID, voteID uuid.UUID, pollID uuid.UUID, optionID uuid.UUID, at time.Time) error
	DeleteVote(ctx context.Context, actor uuid.UUID, pollID uuid.UUID, at time.Time) error
}
