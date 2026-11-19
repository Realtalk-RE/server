package forums

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"log/slog"
	"math"
	"math/rand/v2"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"time"
	"unicode"
	"unicode/utf8"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

// Validation and ownership errors. Handlers map ErrInvalid* to 400,
// ErrForbidden to 403, ErrNotFound to 404 and the conflicts to 409.
var (
	ErrInvalidProfile = errors.New("handle must be 2-30 lowercase letters, digits or underscores")
	ErrInvalidPost    = errors.New("invalid post")
	ErrInvalidPoll    = errors.New("invalid poll")
	ErrInvalidEmbed   = errors.New("invalid attachment")
	ErrInvalidQuery   = errors.New("invalid query")
	ErrForbidden      = errors.New("you can only change your own content")
	ErrNotFound       = errors.New("not found")
	ErrInvalidBanner  = errors.New("banner must be a JPG, PNG or WebP image under 1 MB")
	ErrHandleTaken    = errors.New("that handle is taken")
	ErrProfileMissing = errors.New("pick a handle before posting")
	ErrPollClosed     = errors.New("this poll has ended")
)

// Limits on what one request may carry. The database CHECKs repeat the
// length limits, so a bug here can't let an oversized row through.
const (
	maxBodyRunes        = 2000
	maxThreadPosts      = 9
	minPollOptions      = 2
	maxPollOptions      = 4
	maxPollOptionRunes  = 80
	defaultPollDuration = 24 * time.Hour
	maxPollDuration     = 7 * 24 * time.Hour
	maxCityLabelRunes   = 40
	maxEmbedTextRunes   = 300
	maxEmbedURLLength   = 2048

	// DefaultListLimit and MaxListLimit bound every feed and replies query.
	DefaultListLimit = 30
	MaxListLimit     = 100

	// maxArticleOffset bounds how deep "Show more replies" can page, so an
	// offset can't force the database to sort and skip an unbounded scan.
	maxArticleOffset   = 10000
	maxEpisodeIDLength = 200
)

var (
	handlePattern = regexp.MustCompile(`^[a-z0-9_]{2,30}$`)
	// calcNumberPattern mirrors the calculator's cleanNumber: digits and a
	// dot, nine characters at most.
	calcNumberPattern = regexp.MustCompile(`^[0-9.]{0,9}$`)
)

// ForumService owns the forum use cases: profiles, posts, threads, replies,
// reactions, reposts, shares and polls.
type ForumService struct {
	store      ForumStore
	people     PersonDirectory // nil: new members start as member_NNNN with no photo
	now        func() time.Time
	newID      func() uuid.UUID
	digits     func(n int) string // n random decimal digits
	pickAvatar func(n int) int
}

// NewForumService returns a forum service backed by store.
func NewForumService(store ForumStore) *ForumService {
	return &ForumService{store: store, now: time.Now, newID: uuid.New, digits: randomDigits, pickAvatar: randomDefaultAvatarIndex}
}

// WithPeople lets the service read a new member's email and photo from the
// identity provider when it assigns their first handle.
func (service *ForumService) WithPeople(people PersonDirectory) *ForumService {
	service.people = people
	return service
}

// handleAttempts is how many handles Profile tries before giving up: the
// email-based handle, then that handle with random four-digit suffixes.
const handleAttempts = 8

// Profile returns the acting account's forum profile. A member who doesn't
// have one yet gets one: a unique handle from their verified email (the part
// before the @, plus a random suffix if it's taken) and their photo. They can
// change the handle later with SaveProfile.
func (service *ForumService) Profile(ctx context.Context, actor uuid.UUID) (Profile, error) {
	profile, err := service.store.GetProfile(ctx, actor)
	if !errors.Is(err, ErrNotFound) {
		return profile, err
	}

	person := service.lookupPerson(ctx)
	email := ""
	if len(person.VerifiedEmails) > 0 {
		email = person.VerifiedEmails[0]
	}
	avatar := person.ImageURL
	if avatar != "" && (!validImageURL(avatar) || isPlaceholderPhoto(avatar)) {
		avatar = ""
	}
	if avatar == "" {
		avatar = DefaultAvatarToken(service.pickAvatar(DefaultAvatarCount))
	}
	base := HandleFromEmail(email)
	for attempt := 0; attempt < handleAttempts; attempt++ {
		handle := base
		if attempt > 0 || base == fallbackHandle {
			handle = withSuffix(base, service.digits(4))
		}
		err := service.store.CreateProfile(ctx, Profile{AccountID: actor, Handle: handle, AvatarURL: avatar})
		if errors.Is(err, ErrHandleTaken) {
			continue
		}
		if err != nil {
			return Profile{}, err
		}
		// Re-read: a concurrent first visit may have created it first.
		return service.store.GetProfile(ctx, actor)
	}
	return Profile{}, fmt.Errorf("%w: no free handle after %d tries", ErrHandleTaken, handleAttempts)
}

func (service *ForumService) lookupPerson(ctx context.Context) Person {
	if service.people == nil {
		return Person{}
	}
	clerkUserID, ok := accounts.ClerkUserID(ctx)
	if !ok {
		return Person{}
	}
	person, err := service.people.Person(ctx, clerkUserID)
	if err != nil {
		// A Clerk outage shouldn't stop someone from getting a profile; they
		// start as member_NNNN and can rename themselves.
		slog.WarnContext(ctx, "forums: look up person for handle", "error", err)
		return Person{}
	}
	return person
}

// fallbackHandle is the base handle when there's no usable email.
const fallbackHandle = "member"

// HandleFromEmail turns an email's local part into a handle the profiles
// table accepts: lowercase letters, digits and underscores, 2-30 long.
// "Jason.Coawette+news@gmail.com" becomes "jason_coawette".
func HandleFromEmail(email string) string {
	local, _, _ := strings.Cut(strings.ToLower(strings.TrimSpace(email)), "@")
	local, _, _ = strings.Cut(local, "+")
	var b strings.Builder
	underscore := false
	for _, r := range local {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			underscore = false
		} else if !underscore && b.Len() > 0 {
			b.WriteByte('_')
			underscore = true
		}
	}
	handle := strings.TrimRight(b.String(), "_")
	if len(handle) > 30 {
		handle = strings.TrimRight(handle[:30], "_")
	}
	if len(handle) < 2 {
		return fallbackHandle
	}
	return handle
}

// withSuffix appends _digits, trimming base so the result stays within 30.
func withSuffix(base, digits string) string {
	limit := 30 - len(digits) - 1
	if len(base) > limit {
		base = strings.TrimRight(base[:limit], "_")
	}
	return base + "_" + digits
}

func randomDigits(n int) string {
	var b strings.Builder
	for range n {
		b.WriteByte(byte('0' + rand.IntN(10)))
	}
	return b.String()
}

func bannerContentType(image []byte) string {
	switch detected := http.DetectContentType(image); detected {
	case "image/jpeg", "image/png", "image/webp":
		return detected
	default:
		return ""
	}
}

func (service *ForumService) SetBanner(ctx context.Context, actor uuid.UUID, image []byte) error {
	contentType := bannerContentType(image)
	if contentType == "" || len(image) > MaxBannerBytes {
		return ErrInvalidBanner
	}
	return service.store.SetBanner(ctx, actor, Banner{ContentType: contentType, Image: image})
}

func (service *ForumService) RemoveBanner(ctx context.Context, actor uuid.UUID) error {
	return service.store.DeleteBanner(ctx, actor)
}

func (service *ForumService) Banner(ctx context.Context, handle string) (Banner, error) {
	clean := strings.ToLower(strings.TrimPrefix(strings.TrimSpace(handle), "@"))
	if !handlePattern.MatchString(clean) {
		return Banner{}, ErrNotFound
	}
	return service.store.GetBanner(ctx, clean)
}

func (service *ForumService) SaveProfile(ctx context.Context, actor uuid.UUID, input ProfileInput) (Profile, error) {
	profile, err := validateProfileInput(actor, input.Handle, input.AvatarURL)
	if err != nil {
		return Profile{}, err
	}
	current, err := service.store.GetProfile(ctx, actor)
	if err != nil && !errors.Is(err, ErrNotFound) {
		return Profile{}, err
	}
	if profile.DisplayName, err = keptOrCleaned(input.DisplayName, current.DisplayName, MaxDisplayNameRunes, "name"); err != nil {
		return Profile{}, err
	}
	if profile.Bio, err = keptOrCleaned(input.Bio, current.Bio, MaxBioRunes, "bio"); err != nil {
		return Profile{}, err
	}
	if profile.Location, err = keptOrCleaned(input.Location, current.Location, MaxLocationRunes, "location"); err != nil {
		return Profile{}, err
	}
	if err := service.store.UpsertProfile(ctx, profile); err != nil {
		return Profile{}, err
	}
	return profile, nil
}

// Feed lists top-level posts, newest first, as viewer sees them. viewer is
// uuid.Nil for a signed-out visitor.
func (service *ForumService) Feed(ctx context.Context, viewer uuid.UUID, category string, limit int) ([]Post, error) {
	query, err := validateFeedQuery(category, limit)
	if err != nil {
		return nil, err
	}
	return service.store.ListFeed(ctx, viewer, query)
}

func (service *ForumService) PublicProfile(ctx context.Context, viewer uuid.UUID, handle, tab string, limit int) (PublicProfile, []Post, error) {
	clean := strings.ToLower(strings.TrimPrefix(strings.TrimSpace(handle), "@"))
	if !handlePattern.MatchString(clean) {
		return PublicProfile{}, nil, ErrNotFound
	}
	profileTab, err := parseProfileTab(tab)
	if err != nil {
		return PublicProfile{}, nil, err
	}
	profile, err := service.store.GetPublicProfile(ctx, clean)
	if err != nil {
		return PublicProfile{}, nil, err
	}
	posts, err := service.store.ListFeed(ctx, viewer, FeedQuery{Author: clean, Tab: profileTab, Limit: clampLimit(limit)})
	if err != nil {
		return PublicProfile{}, nil, err
	}
	return profile, posts, nil
}

// Post returns one post as viewer sees it.
func (service *ForumService) Post(ctx context.Context, viewer, postID uuid.UUID) (Post, error) {
	return service.store.GetPost(ctx, viewer, postID)
}

// Replies lists the replies to parentID, oldest first.
func (service *ForumService) Replies(ctx context.Context, viewer, parentID uuid.UUID, limit int) ([]Post, error) {
	return service.store.ListReplies(ctx, viewer, parentID, clampLimit(limit))
}

// ArticleReplies lists a page of the top-level takes on an article, sorted
// "top" (by engagement, the default) or "latest" (newest first), and
// whether more follow the page.
func (service *ForumService) ArticleReplies(ctx context.Context, viewer, articleID uuid.UUID, sort string, limit, offset int) ([]Post, bool, error) {
	query, err := validateArticlePostsQuery(articleID, sort, limit, offset)
	if err != nil {
		return nil, false, err
	}
	// One extra row answers "is there more?" without a separate count query.
	page := query
	page.Limit = query.Limit + 1
	posts, err := service.store.ListArticlePosts(ctx, viewer, page)
	if err != nil {
		return nil, false, err
	}
	if len(posts) > query.Limit {
		return posts[:query.Limit], true, nil
	}
	return posts, false, nil
}

// ReplyToArticle publishes body as a take on an article. A take belongs to
// the story, not a forum, so it has no category or market. An article that
// doesn't exist or isn't published is ErrNotFound.
func (service *ForumService) ReplyToArticle(ctx context.Context, actor, articleID uuid.UUID, body string) (Post, error) {
	trimmed, err := validateBody(body)
	if err != nil {
		return Post{}, err
	}
	if articleID == uuid.Nil {
		return Post{}, ErrNotFound
	}
	record := PostRecord{
		ID:        service.newID(),
		AuthorID:  actor,
		ArticleID: &articleID,
		Body:      trimmed,
		CreatedAt: service.now(),
	}
	if err := service.store.CreatePosts(ctx, actor, []PostRecord{record}, nil); err != nil {
		return Post{}, err
	}
	return service.store.GetPost(ctx, actor, record.ID)
}

func (service *ForumService) EpisodeReplies(ctx context.Context, viewer uuid.UUID, episodeID, sort string, limit, offset int) ([]Post, bool, error) {
	if !validEpisodeID(episodeID) {
		return nil, false, ErrNotFound
	}
	articleQuery, err := validateArticlePostsQuery(uuid.Nil, sort, limit, offset)
	if err != nil {
		return nil, false, err
	}
	page := EpisodePostsQuery{EpisodeID: episodeID, Sort: articleQuery.Sort, Limit: articleQuery.Limit + 1, Offset: articleQuery.Offset}
	posts, err := service.store.ListEpisodePosts(ctx, viewer, page)
	if err != nil {
		return nil, false, err
	}
	if len(posts) > articleQuery.Limit {
		return posts[:articleQuery.Limit], true, nil
	}
	return posts, false, nil
}

func (service *ForumService) ReplyToEpisode(ctx context.Context, actor uuid.UUID, episodeID, body string) (Post, error) {
	if !validEpisodeID(episodeID) {
		return Post{}, ErrNotFound
	}
	trimmed, err := validateBody(body)
	if err != nil {
		return Post{}, err
	}
	record := PostRecord{
		ID:        service.newID(),
		AuthorID:  actor,
		EpisodeID: &episodeID,
		Body:      trimmed,
		CreatedAt: service.now(),
	}
	if err := service.store.CreatePosts(ctx, actor, []PostRecord{record}, nil); err != nil {
		return Post{}, err
	}
	return service.store.GetPost(ctx, actor, record.ID)
}

func validEpisodeID(id string) bool {
	if id == "" || len(id) > maxEpisodeIDLength || !utf8.ValidString(id) {
		return false
	}
	for _, r := range id {
		if unicode.IsSpace(r) || unicode.IsControl(r) {
			return false
		}
	}
	return true
}

func episodeOf(parent Post) *string {
	if parent.EpisodeID == "" {
		return nil
	}
	id := parent.EpisodeID
	return &id
}

// CreatePost publishes a composed post: the first post with its poll and
// embed, and every "Add to thread" post chained under it, in one
// transaction.
func (service *ForumService) CreatePost(ctx context.Context, actor uuid.UUID, input NewPost) (Post, error) {
	post, err := validateNewPost(input)
	if err != nil {
		return Post{}, err
	}
	records, poll := buildPostRecords(actor, post, service.now(), service.newID)
	if err := service.store.CreatePosts(ctx, actor, records, poll); err != nil {
		return Post{}, err
	}
	return service.store.GetPost(ctx, actor, records[0].ID)
}

// Reply publishes body as a reply to parentID. A reply joins its parent's
// forum and market - or its parent's article - so it always shows up where
// the conversation is.
func (service *ForumService) Reply(ctx context.Context, actor, parentID uuid.UUID, body string) (Post, error) {
	trimmed, err := validateBody(body)
	if err != nil {
		return Post{}, err
	}
	parent, err := service.store.GetPost(ctx, actor, parentID)
	if err != nil {
		return Post{}, err
	}
	record := PostRecord{
		ID:        service.newID(),
		AuthorID:  actor,
		ParentID:  &parent.ID,
		ArticleID: articleOf(parent),
		EpisodeID: episodeOf(parent),
		Category:  parent.Category,
		CityLabel: parent.CityLabel,
		Body:      trimmed,
		CreatedAt: service.now(),
	}
	if err := service.store.CreatePosts(ctx, actor, []PostRecord{record}, nil); err != nil {
		return Post{}, err
	}
	return service.store.GetPost(ctx, actor, record.ID)
}

// EditPost changes the body and sentiment of the actor's own post. Anyone
// else's post returns ErrForbidden.
func (service *ForumService) EditPost(ctx context.Context, actor, postID uuid.UUID, body string, sentiment Sentiment) (Post, error) {
	edit, err := validatePostEdit(body, sentiment)
	if err != nil {
		return Post{}, err
	}
	if err := service.store.UpdatePost(ctx, actor, postID, edit, service.now()); err != nil {
		return Post{}, err
	}
	return service.store.GetPost(ctx, actor, postID)
}

// DeletePost deletes the actor's own post, with its replies, reactions and
// poll. Anyone else's post returns ErrForbidden.
func (service *ForumService) DeletePost(ctx context.Context, actor, postID uuid.UUID) error {
	return service.store.DeletePost(ctx, actor, postID)
}

// React sets the actor's one reaction on a post, replacing any earlier one.
func (service *ForumService) React(ctx context.Context, actor, postID uuid.UUID, kind ReactionKind) error {
	if !validReactionKind(kind) {
		return fmt.Errorf("%w: unknown reaction %q", ErrInvalidPost, kind)
	}
	return service.store.SetReaction(ctx, actor, service.newID(), postID, kind)
}

// Unreact removes the actor's reaction from a post. Removing a reaction
// that isn't there is not an error.
func (service *ForumService) Unreact(ctx context.Context, actor, postID uuid.UUID) error {
	return service.store.DeleteReaction(ctx, actor, postID)
}

// Repost reposts a post as the actor. Reposting twice is not an error.
func (service *ForumService) Repost(ctx context.Context, actor, postID uuid.UUID) error {
	return service.store.AddRepost(ctx, actor, service.newID(), postID)
}

// Unrepost undoes the actor's repost.
func (service *ForumService) Unrepost(ctx context.Context, actor, postID uuid.UUID) error {
	return service.store.DeleteRepost(ctx, actor, postID)
}

// Share records that the actor shared a post. Each account counts once.
func (service *ForumService) Share(ctx context.Context, actor, postID uuid.UUID) error {
	return service.store.AddShare(ctx, actor, service.newID(), postID)
}

// RecordView counts one view of a post per browser. The cookie token is
// hashed before it is stored, so the table never holds a usable session id.
func (service *ForumService) RecordView(ctx context.Context, viewer, postID uuid.UUID, token string) error {
	if token == "" {
		return ErrInvalidPost
	}
	digest := sha256.Sum256([]byte(token))
	return service.store.AddView(ctx, viewer, postID, hex.EncodeToString(digest[:]))
}

// Vote sets the actor's vote in a poll, replacing any earlier vote, while
// the poll is open.
func (service *ForumService) Vote(ctx context.Context, actor, pollID, optionID uuid.UUID) error {
	if optionID == uuid.Nil {
		return fmt.Errorf("%w: option is required", ErrInvalidPoll)
	}
	return service.store.SetVote(ctx, actor, service.newID(), pollID, optionID, service.now())
}

// Unvote removes the actor's vote while the poll is open.
func (service *ForumService) Unvote(ctx context.Context, actor, pollID uuid.UUID) error {
	return service.store.DeleteVote(ctx, actor, pollID, service.now())
}

func keptOrCleaned(next *string, current string, maxRunes int, field string) (string, error) {
	if next == nil {
		return current, nil
	}
	clean := strings.Join(strings.Fields(*next), " ")
	if utf8.RuneCountInString(clean) > maxRunes {
		return "", fmt.Errorf("%w: %s must be %d characters or fewer", ErrInvalidProfile, field, maxRunes)
	}
	return clean, nil
}

func validateProfileInput(actor uuid.UUID, handle, avatarURL string) (Profile, error) {
	cleanHandle := strings.ToLower(strings.TrimPrefix(strings.TrimSpace(handle), "@"))
	if !handlePattern.MatchString(cleanHandle) {
		return Profile{}, ErrInvalidProfile
	}
	cleanAvatar := strings.TrimSpace(avatarURL)
	if cleanAvatar != "" && !validDefaultAvatar(cleanAvatar) && !validImageURL(cleanAvatar) {
		return Profile{}, fmt.Errorf("%w: avatar must be an https URL or a default avatar", ErrInvalidProfile)
	}
	return Profile{AccountID: actor, Handle: cleanHandle, AvatarURL: cleanAvatar}, nil
}

func parseProfileTab(raw string) (ProfileTab, error) {
	switch ProfileTab(raw) {
	case "", ProfileTabPosts:
		return ProfileTabPosts, nil
	case ProfileTabReplies:
		return ProfileTabReplies, nil
	case ProfileTabArticles:
		return ProfileTabArticles, nil
	}
	return "", fmt.Errorf("%w: unknown profile tab %q", ErrInvalidQuery, raw)
}

func validateFeedQuery(category string, limit int) (FeedQuery, error) {
	query := FeedQuery{Limit: clampLimit(limit)}
	if category == "" || category == "all" {
		return query, nil
	}
	if !validCategory(Category(category)) {
		return FeedQuery{}, fmt.Errorf("%w: unknown category %q", ErrInvalidQuery, category)
	}
	query.Category = Category(category)
	return query, nil
}

func validateArticlePostsQuery(articleID uuid.UUID, sort string, limit, offset int) (ArticlePostsQuery, error) {
	query := ArticlePostsQuery{ArticleID: articleID, Sort: ArticleSortTop, Limit: clampLimit(limit)}
	switch ArticleSort(sort) {
	case "", ArticleSortTop:
	case ArticleSortLatest:
		query.Sort = ArticleSortLatest
	default:
		return ArticlePostsQuery{}, fmt.Errorf("%w: unknown sort %q", ErrInvalidQuery, sort)
	}
	if offset < 0 || offset > maxArticleOffset {
		return ArticlePostsQuery{}, fmt.Errorf("%w: offset must be 0 to %d", ErrInvalidQuery, maxArticleOffset)
	}
	query.Offset = offset
	return query, nil
}

// articleOf is the article a reply to parent belongs to: the parent's own,
// or none for a forum post.
func articleOf(parent Post) *uuid.UUID {
	if parent.ArticleID == uuid.Nil {
		return nil
	}
	id := parent.ArticleID
	return &id
}

func clampLimit(limit int) int {
	switch {
	case limit <= 0:
		return DefaultListLimit
	case limit > MaxListLimit:
		return MaxListLimit
	default:
		return limit
	}
}

// validateNewPost checks a composed post and returns a cleaned copy; the
// caller's value is never modified.
func validateNewPost(input NewPost) (NewPost, error) {
	if !validCategory(input.Category) {
		return NewPost{}, fmt.Errorf("%w: unknown category %q", ErrInvalidPost, input.Category)
	}
	if !validSentiment(input.Sentiment) {
		return NewPost{}, fmt.Errorf("%w: unknown sentiment %q", ErrInvalidPost, input.Sentiment)
	}
	cityLabel := strings.TrimSpace(input.CityLabel)
	if utf8.RuneCountInString(cityLabel) > maxCityLabelRunes {
		return NewPost{}, fmt.Errorf("%w: market label is too long", ErrInvalidPost)
	}

	body := strings.TrimSpace(input.Body)
	if utf8.RuneCountInString(body) > maxBodyRunes {
		return NewPost{}, fmt.Errorf("%w: post is longer than %d characters", ErrInvalidPost, maxBodyRunes)
	}
	if body == "" && input.Poll == nil && input.Embed == nil {
		return NewPost{}, fmt.Errorf("%w: write something, add a poll or attach something", ErrInvalidPost)
	}
	if input.Poll != nil && input.Embed != nil {
		return NewPost{}, fmt.Errorf("%w: a post can have a poll or an attachment, not both", ErrInvalidPost)
	}

	embed, err := validateEmbed(input.Embed)
	if err != nil {
		return NewPost{}, err
	}
	poll, err := validatePoll(input.Poll)
	if err != nil {
		return NewPost{}, err
	}
	thread, err := validateThread(input.Thread)
	if err != nil {
		return NewPost{}, err
	}

	return NewPost{
		Category:  input.Category,
		CityLabel: cityLabel,
		Sentiment: input.Sentiment,
		Body:      body,
		Embed:     embed,
		Poll:      poll,
		Thread:    thread,
	}, nil
}

func validateBody(body string) (string, error) {
	trimmed := strings.TrimSpace(body)
	if trimmed == "" {
		return "", fmt.Errorf("%w: write something first", ErrInvalidPost)
	}
	if utf8.RuneCountInString(trimmed) > maxBodyRunes {
		return "", fmt.Errorf("%w: post is longer than %d characters", ErrInvalidPost, maxBodyRunes)
	}
	return trimmed, nil
}

func validatePostEdit(body string, sentiment Sentiment) (PostEdit, error) {
	trimmed, err := validateBody(body)
	if err != nil {
		return PostEdit{}, err
	}
	if !validSentiment(sentiment) {
		return PostEdit{}, fmt.Errorf("%w: unknown sentiment %q", ErrInvalidPost, sentiment)
	}
	return PostEdit{Body: trimmed, Sentiment: sentiment}, nil
}

func validateThread(thread []string) ([]string, error) {
	if len(thread) > maxThreadPosts {
		return nil, fmt.Errorf("%w: a thread can add at most %d posts", ErrInvalidPost, maxThreadPosts)
	}
	cleaned := make([]string, 0, len(thread))
	for _, body := range thread {
		trimmed := strings.TrimSpace(body)
		// An empty "Add to thread" box is just left out, like an unused
		// composer row, rather than rejected.
		if trimmed == "" {
			continue
		}
		if utf8.RuneCountInString(trimmed) > maxBodyRunes {
			return nil, fmt.Errorf("%w: thread post is longer than %d characters", ErrInvalidPost, maxBodyRunes)
		}
		cleaned = append(cleaned, trimmed)
	}
	return cleaned, nil
}

func validatePoll(poll *NewPoll) (*NewPoll, error) {
	if poll == nil {
		return nil, nil
	}
	options := make([]string, 0, len(poll.Options))
	seen := make(map[string]bool, len(poll.Options))
	for _, option := range poll.Options {
		label := strings.TrimSpace(option)
		if label == "" {
			continue
		}
		if utf8.RuneCountInString(label) > maxPollOptionRunes {
			return nil, fmt.Errorf("%w: options are at most %d characters", ErrInvalidPoll, maxPollOptionRunes)
		}
		key := strings.ToLower(label)
		if seen[key] {
			return nil, fmt.Errorf("%w: options must be different", ErrInvalidPoll)
		}
		seen[key] = true
		options = append(options, label)
	}
	if len(options) < minPollOptions || len(options) > maxPollOptions {
		return nil, fmt.Errorf("%w: a poll has %d to %d options", ErrInvalidPoll, minPollOptions, maxPollOptions)
	}

	duration := poll.Duration
	if duration == 0 {
		duration = defaultPollDuration
	}
	if duration < time.Hour || duration > maxPollDuration {
		return nil, fmt.Errorf("%w: a poll runs from 1 hour to 7 days", ErrInvalidPoll)
	}
	return &NewPoll{Options: options, Duration: duration}, nil
}

func validateEmbed(embed *Embed) (*Embed, error) {
	if embed == nil {
		return nil, nil
	}
	switch embed.Kind {
	case EmbedProperty:
		if embed.Property == nil || embed.Calculation != nil {
			return nil, fmt.Errorf("%w: property attachment needs property details", ErrInvalidEmbed)
		}
		property, err := validatePropertyEmbed(*embed.Property)
		if err != nil {
			return nil, err
		}
		return &Embed{Kind: EmbedProperty, Property: &property}, nil
	case EmbedCalculation:
		if embed.Calculation == nil || embed.Property != nil {
			return nil, fmt.Errorf("%w: calculation attachment needs its inputs", ErrInvalidEmbed)
		}
		calculation, err := validateCalculationEmbed(*embed.Calculation)
		if err != nil {
			return nil, err
		}
		return &Embed{Kind: EmbedCalculation, Calculation: &calculation}, nil
	default:
		return nil, fmt.Errorf("%w: unknown attachment %q", ErrInvalidEmbed, embed.Kind)
	}
}

func validatePropertyEmbed(property PropertyEmbed) (PropertyEmbed, error) {
	texts := []string{property.ListingID, property.ImageAlt, property.Near, property.Specs, property.Caption, property.Date}
	for _, text := range texts {
		if utf8.RuneCountInString(text) > maxEmbedTextRunes {
			return PropertyEmbed{}, fmt.Errorf("%w: property text is too long", ErrInvalidEmbed)
		}
	}
	numbers := []float64{property.Price, property.OriginalPrice, property.Rent, property.Costs, property.CashFlow}
	for _, number := range numbers {
		if math.IsNaN(number) || math.IsInf(number, 0) || math.Abs(number) > 1e10 {
			return PropertyEmbed{}, fmt.Errorf("%w: property numbers are out of range", ErrInvalidEmbed)
		}
	}
	if property.Price <= 0 {
		return PropertyEmbed{}, fmt.Errorf("%w: property needs a price", ErrInvalidEmbed)
	}
	if property.Image != "" && !validImageURL(property.Image) {
		return PropertyEmbed{}, fmt.Errorf("%w: property image must be a site path or https URL", ErrInvalidEmbed)
	}
	cleaned := property
	cleaned.ListingID = strings.TrimSpace(property.ListingID)
	cleaned.Specs = strings.TrimSpace(property.Specs)
	return cleaned, nil
}

func validateCalculationEmbed(calculation CalculationEmbed) (CalculationEmbed, error) {
	fields := []struct {
		name     string
		value    string
		required bool
	}{
		{"price", calculation.Price, true},
		{"down", calculation.Down, false},
		{"rate", calculation.Rate, false},
		{"rent", calculation.Rent, true},
		{"tax", calculation.Tax, false},
		{"ins", calculation.Ins, false},
	}
	for _, field := range fields {
		if !calcNumberPattern.MatchString(field.value) {
			return CalculationEmbed{}, fmt.Errorf("%w: %s must be a number", ErrInvalidEmbed, field.name)
		}
		if field.value == "" {
			if field.required {
				return CalculationEmbed{}, fmt.Errorf("%w: %s is required", ErrInvalidEmbed, field.name)
			}
			continue
		}
		if _, err := strconv.ParseFloat(field.value, 64); err != nil {
			return CalculationEmbed{}, fmt.Errorf("%w: %s must be a number", ErrInvalidEmbed, field.name)
		}
	}
	return calculation, nil
}

// validImageURL accepts a same-site absolute path or an https URL - never
// javascript:, data: or plain http, which a feed would render to everyone.
func validImageURL(raw string) bool {
	if len(raw) > maxEmbedURLLength {
		return false
	}
	if strings.HasPrefix(raw, "/") && !strings.HasPrefix(raw, "//") {
		return true
	}
	parsed, err := url.Parse(raw)
	return err == nil && parsed.Scheme == "https" && parsed.Host != ""
}

// buildPostRecords turns a validated post into the rows to insert: the
// first post (carrying the poll and embed) and its thread chained beneath
// it, each a reply to the one before.
func buildPostRecords(actor uuid.UUID, post NewPost, now time.Time, newID func() uuid.UUID) ([]PostRecord, *PollRecord) {
	first := PostRecord{
		ID:        newID(),
		AuthorID:  actor,
		Category:  post.Category,
		CityLabel: post.CityLabel,
		Sentiment: post.Sentiment,
		Body:      post.Body,
		Embed:     post.Embed,
		CreatedAt: now,
	}
	records := []PostRecord{first}
	for index, body := range post.Thread {
		parentID := records[len(records)-1].ID
		records = append(records, PostRecord{
			ID:        newID(),
			AuthorID:  actor,
			ParentID:  &parentID,
			Category:  post.Category,
			CityLabel: post.CityLabel,
			Body:      body,
			// Each thread post is a microsecond later than the last, so
			// ordering by created_at keeps the thread in the order written.
			CreatedAt: now.Add(time.Duration(index+1) * time.Microsecond),
		})
	}

	if post.Poll == nil {
		return records, nil
	}
	poll := &PollRecord{ID: newID(), PostID: first.ID, AuthorID: actor, EndsAt: now.Add(post.Poll.Duration)}
	for position, label := range post.Poll.Options {
		poll.Options = append(poll.Options, PollOptionRecord{ID: newID(), Position: position, Label: label})
	}
	return records, poll
}

func validCategory(category Category) bool {
	switch category {
	case CategorySingleFamily, CategoryMultifamily, CategoryShortTerm, CategoryFixers, CategoryLand:
		return true
	}
	return false
}

func validSentiment(sentiment Sentiment) bool {
	switch sentiment {
	case SentimentNone, SentimentUp, SentimentDown:
		return true
	}
	return false
}

func validReactionKind(kind ReactionKind) bool {
	switch kind {
	case ReactionLike, ReactionBull, ReactionBear:
		return true
	}
	return false
}
