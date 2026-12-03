package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/url"
	"os"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/db"
	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/ads"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/auth"
	"github.com/BetterGuests/BetterGuests-Server/internal/dealpolls"
	"github.com/BetterGuests/BetterGuests-Server/internal/editormcp"
	"github.com/BetterGuests/BetterGuests-Server/internal/forums"
	"github.com/BetterGuests/BetterGuests-Server/internal/geo"
	"github.com/BetterGuests/BetterGuests-Server/internal/indexvotes"
	"github.com/BetterGuests/BetterGuests-Server/internal/landlord"
	"github.com/BetterGuests/BetterGuests-Server/internal/listings"
	"github.com/BetterGuests/BetterGuests-Server/internal/live"
	"github.com/BetterGuests/BetterGuests-Server/internal/logging"
	"github.com/BetterGuests/BetterGuests-Server/internal/market"
	"github.com/BetterGuests/BetterGuests-Server/internal/metering"
	"github.com/BetterGuests/BetterGuests-Server/internal/notifications"
	"github.com/BetterGuests/BetterGuests-Server/internal/payments"
	"github.com/BetterGuests/BetterGuests-Server/internal/podcasts"
	"github.com/BetterGuests/BetterGuests-Server/internal/portfolio"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
	"github.com/BetterGuests/BetterGuests-Server/internal/wishlist"
	"github.com/jackc/pgx/v5/pgxpool"
)

func main() {
	logging.Configure()

	if err := run(); err != nil {
		slog.Error("Server failed", "error", err)
		os.Exit(1)
	}
}

func run() error {

	// D A T A B A S E

	config, err := db.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("database config: %w", err)
	}

	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	pool, err := db.Open(ctx, config)
	if err != nil {
		return fmt.Errorf("database connection: %w", err)
	}
	defer pool.Close()

	// SECURITY.md: "Monitor slow queries and connection usage". Slow
	// individual queries are logged by db.SlowQueryTracer (wired in
	// db.Open); this covers the complementary concern of the pool as a
	// whole slowly running out of connections.
	go logPoolStatsPeriodically(pool)

	// S E R V E R

	origins, err := allowedOrigins()
	if err != nil {
		return fmt.Errorf("CORS configuration: %w", err)
	}
	clerkConfig, err := auth.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("clerk configuration: %w", err)
	}
	clerkVerifier, err := auth.NewClerkTokenVerifier(clerkConfig)
	if err != nil {
		return fmt.Errorf("clerk configuration: %w", err)
	}
	paymentsConfig, err := payments.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("stripe configuration: %w", err)
	}
	notificationsConfig, err := notifications.ConfigFromEnv()
	if err != nil {
		return fmt.Errorf("resend configuration: %w", err)
	}

	accountService := accounts.NewAccountService(accounts.NewPostgresAccountStore(pool))
	authService := auth.NewAuthService(clerkVerifier, accountService)
	authenticator := auth.NewAuthenticator(authService)

	emailSender := notifications.NewResendEmailSender(notificationsConfig)
	stripeCheckout := payments.NewStripeCheckoutSessionCreator(paymentsConfig)
	paymentService := payments.NewPaymentService(
		stripeCheckout,
		stripeCheckout,
		payments.NewPostgresSubscriptionStore(pool),
		payments.NewPostgresPurchaseStore(pool),
		emailSender,
		payments.MembershipPricing{
			MonthlyPriceID: paymentsConfig.MembershipMonthlyPriceID,
			YearlyPriceID:  paymentsConfig.MembershipYearlyPriceID,
		},
	)
	adService := ads.NewAdService(ads.NewPostgresAdStore(pool), stripeCheckout)
	paymentService.WithAdTopUps(adService)
	paymentHandler := payments.NewHTTPHandler(paymentService, paymentsConfig.WebhookSecret, origins)
	paymentHandler.EnableBilling(payments.NewPostgresSubscriptionStore(pool), stripeCheckout, stripeCheckout)

	// cmd/articles-worker writes articles; the api only reads them and lets
	// reviewers change their status, so no Anthropic/feed dependencies are
	// loaded here.
	articleStore := articles.NewPostgresArticleStore(pool)
	articlesHandler := articles.NewHTTPHandler(articleStore)
	emailDirectory, err := auth.NewClerkEmailDirectory(clerkConfig)
	if err != nil {
		return fmt.Errorf("clerk email directory: %w", err)
	}
	editors := articles.NewEditors(articles.ReviewConfigFromEnv(), emailDirectory)
	articlesHandler.EnableReview(articleStore, editors)
	var photoMirror *uploads.ImageMirror
	imageStore, err := uploads.NewImageStoreFromEnv()
	switch {
	case errors.Is(err, uploads.ErrUploadsNotConfigured):
		slog.Info("Article picture uploads disabled", "reason", err.Error())
	case err != nil:
		return fmt.Errorf("article picture storage: %w", err)
	default:
		photoMirror = uploads.NewImageMirror(imageStore, nil)
		articlesHandler.EnablePictures(photoMirror)
		articlesHandler.EnableArticleImages(imageStore)
	}

	editorMCPRoutes, err := newEditorMCPRoutes(clerkConfig, articleStore, editors)
	if err != nil {
		return fmt.Errorf("editor mcp: %w", err)
	}

	meterHandler := metering.NewHTTPHandler(metering.NewService(
		metering.NewPostgresStore(pool),
		metering.EditorsOrMembers(
			editors,
			payments.SubscriptionMembership{Reader: payments.NewPostgresSubscriptionStore(pool)},
		),
	))

	geoHandler := geo.NewHTTPHandler(geo.NewGeoService(geo.NewBigDataCloudPlaceSource()))

	liveHandler := live.NewHTTPHandler(live.NewLiveService(
		live.NewYouTubeVideoSource(live.ConfigFromEnv()),
		live.NewPostgresLiveStore(pool),
	))

	// Monthly median rent per metro from Zillow's public ZORI file, cached
	// in memory; warmed now so the first visitor doesn't wait on the download.
	marketService := market.NewMarketService(market.NewZillowRentSource())
	go marketService.Warm(context.Background())
	marketHandler := market.NewHTTPHandler(marketService)

	// Market profiles: the plain-English read (internal/market/profiles.json)
	// plus median price (Zillow ZHVI) and median rent / rent growth (ZORI).
	marketValues := market.NewMarketService(market.NewZillowValueSource())
	go marketValues.Warm(context.Background())
	marketProfiles, err := market.DefaultProfiles()
	if err != nil {
		return fmt.Errorf("market profiles: %w", err)
	}
	profileHandler := market.NewProfileHandler(market.NewProfileService(marketProfiles, marketService, marketValues))

	// The map's info views (rent growth, median price) by zip, painted over
	// each market's map area. The zip files refresh in the background every
	// 12 h; a request never waits on a download.
	zipPoints, err := market.DefaultZipPoints()
	if err != nil {
		return fmt.Errorf("zip centroids: %w", err)
	}
	keepZips := market.ZipFilter(zipPoints)
	layerService := market.NewLayerService(zipPoints,
		market.NewZillowZipRentSource(keepZips), market.NewZillowZipValueSource(keepZips)).
		WithFlood(market.NewFEMAFloodSource(""))
	if crimeKey := os.Getenv("FBI_CRIME_API"); crimeKey != "" {
		layerService.WithCrime(market.NewFBICrimeSource("", crimeKey))
		go layerService.RunCrime(context.Background())
	}
	go layerService.Run(context.Background())
	layerHandler := market.NewLayerHandler(layerService)

	// A member's first GET /me/profile assigns a unique handle from their
	// verified email; they can rename it in Settings.
	forumHandler := forums.NewHTTPHandler(
		forums.NewForumService(forums.NewPostgresForumStore(pool)).WithPeople(emailDirectory),
	)

	listingsService := listings.NewService(
		listings.NewRentCastSource(listings.ConfigFromEnv()),
		listings.NewPostgresMemberStore(pool),
	).WithGeocoder(listings.NewCensusGeocoder()).WithImageFinder(listings.NewPageImageFinder()).WithPhotos(bridgePhotos())
	if photoMirror != nil {
		listings.AllowImageHosts(photoMirror.PublicHost())
		listingsService.WithPhotoMirror(photoMirror)
	}
	listingsHandler := listings.NewHTTPHandler(listingsService)

	podcastShows, err := podcasts.DefaultShows()
	if err != nil {
		return fmt.Errorf("podcast shows: %w", err)
	}
	podcastHandler := podcasts.NewHTTPHandler(podcasts.NewService(podcastShows,
		podcasts.NewRSSReader(),
		podcasts.NewYouTubePlaylistReader(podcasts.YouTubeAPIKeyFromEnv()),
		podcasts.NewPostgresPodcastStore(pool),
	))

	// Landlord tools: manager reviews, what members paid, shared deals.
	landlordHandler := landlord.NewHTTPHandler(landlord.NewService(landlord.NewPostgresStore(pool)))
	portfolioHandler := portfolio.NewHTTPHandler(portfolio.NewService(portfolio.NewPostgresStore(pool)).WithValues(marketValues))

	// "Would you buy this?" polls (/polls): members post a home, everyone
	// votes Buy / Pass / Counter and may say why.
	dealPollHandler := dealpolls.NewHTTPHandler(dealpolls.NewService(dealpolls.NewPostgresStore(pool)))

	indexVoteHandler := indexvotes.NewHTTPHandler(indexvotes.NewIndexVoteService(indexvotes.NewPostgresIndexVoteStore(pool)))

	wishlistHandler := wishlist.NewHTTPHandler(wishlist.NewWishlistService(wishlist.NewPostgresWishlistStore(pool)))

	adHandler := ads.NewHTTPHandler(adService, editors, paymentHandler.ReturnOrigin)

	api := http.NewServeMux()
	api.HandleFunc("POST /api/v1/checkout-sessions", paymentHandler.CreateCheckoutSession)
	api.HandleFunc("GET /api/v1/me/billing", paymentHandler.Billing)
	api.HandleFunc("POST /api/v1/billing-portal-sessions", paymentHandler.CreatePortalSession)
	notifications.NewPreferencesHandler(notifications.NewPostgresPreferenceStore(pool)).Routes(api)
	api.HandleFunc("POST /api/v1/meter", meterHandler.Use)
	api.HandleFunc("GET /api/v1/review/articles", articlesHandler.ReviewQueue)
	api.HandleFunc("PATCH /api/v1/review/articles/{id}", articlesHandler.Review)
	api.HandleFunc("GET /api/v1/review/me", articlesHandler.Editor)
	api.HandleFunc("PUT /api/v1/review/articles/{id}/content", articlesHandler.Edit)
	api.HandleFunc("POST /api/v1/review/articles/images", articlesHandler.PictureUpload)
	api.HandleFunc("POST /api/v1/listings", listingsHandler.Create)
	api.HandleFunc("DELETE /api/v1/listings/{id}", listingsHandler.Delete)
	forumHandler.Routes(api)
	dealPollHandler.Routes(api)
	adHandler.Routes(api)
	indexVoteHandler.Routes(api)
	landlordHandler.Routes(api)
	portfolioHandler.Routes(api)
	wishlistHandler.Routes(api)

	// Forum reads are public (the feed is shown signed out, like articles)
	// but still personalised when a session token is sent, so they sit in
	// front of the required-auth mux behind optional authentication. The
	// more specific GET patterns win over the "/" fallback.
	forumReads := http.NewServeMux()
	forumHandler.PublicRoutes(forumReads)
	apiRoot := http.NewServeMux()
	apiRoot.Handle("GET /api/v1/posts", authenticator.Optional(forumReads))
	apiRoot.Handle("GET /api/v1/posts/{id}", authenticator.Optional(forumReads))
	apiRoot.Handle("POST /api/v1/posts/{id}/view", authenticator.Optional(forumReads))
	apiRoot.Handle("GET /api/v1/posts/{id}/replies", authenticator.Optional(forumReads))
	apiRoot.Handle("GET /api/v1/profiles/{handle}", authenticator.Optional(forumReads))
	// A story's discussion (N3b) is public the same way; posting a take goes
	// through the required-auth mux like every other forum write.
	apiRoot.Handle("GET /api/v1/articles/{slug}/replies", authenticator.Optional(forumReads))
	// One article, public like the feed (GET /api/v1/articles itself is
	// mounted in routes()).
	apiRoot.HandleFunc("GET /api/v1/articles/{slug}", articlesHandler.Article)
	apiRoot.HandleFunc("GET /api/v1/article-images/{path...}", articlesHandler.ArticlePicture)
	// Market data, public like the feed - the home page chart shows signed out.
	apiRoot.HandleFunc("GET /api/v1/markets/{code}/rent", marketHandler.Rent)
	apiRoot.HandleFunc("GET /api/v1/markets/{code}/layers", layerHandler.Layers)
	apiRoot.HandleFunc("GET /api/v1/map/layers", layerHandler.Viewport)
	apiRoot.HandleFunc("GET /api/v1/markets", profileHandler.List)
	apiRoot.HandleFunc("GET /api/v1/markets/{code}", profileHandler.Get)
	// Listings, public like the feed - the map shows signed out. Posting or
	// deleting one goes through the required-auth mux.
	// Deal polls read like the forum: public, personalised when signed in.
	dealPollReads := http.NewServeMux()
	dealPollHandler.PublicRoutes(dealPollReads)
	adHandler.PublicRoutes(apiRoot)
	apiRoot.Handle("GET /api/v1/deal-polls", authenticator.Optional(dealPollReads))
	apiRoot.Handle("GET /api/v1/deal-polls/{id}", authenticator.Optional(dealPollReads))
	indexVoteReads := http.NewServeMux()
	indexVoteHandler.PublicRoutes(indexVoteReads)
	apiRoot.Handle("GET /api/v1/index-votes", authenticator.Optional(indexVoteReads))
	// Landlord tools read publicly; a signed-in viewer also sees their own
	// review. A shared deal is readable by anyone holding its link.
	landlordReads := http.NewServeMux()
	landlordHandler.PublicRoutes(landlordReads)
	apiRoot.Handle("GET /api/v1/managers", authenticator.Optional(landlordReads))
	apiRoot.Handle("GET /api/v1/prices", landlordReads)
	apiRoot.Handle("GET /api/v1/prices/{zip}", landlordReads)
	apiRoot.Handle("GET /api/v1/shared-deals/{token}", landlordReads)
	apiRoot.HandleFunc("GET /api/v1/podcasts", podcastHandler.List)
	apiRoot.HandleFunc("GET /api/v1/podcasts/{show}/episodes", podcastHandler.Episodes)
	// The channel's finished videos (home page rail), from the same YouTube
	// check as the live banner.
	apiRoot.HandleFunc("GET /api/v1/videos", liveHandler.Videos)
	apiRoot.HandleFunc("GET /api/v1/geo/reverse", geoHandler.Reverse)
	apiRoot.HandleFunc("GET /api/v1/listings", listingsHandler.List)
	apiRoot.HandleFunc("GET /api/v1/listings/{id}", listingsHandler.Get)
	apiRoot.Handle("GET /api/v1/listings/lookup", authenticator.Middleware(http.HandlerFunc(listingsHandler.Lookup)))
	apiRoot.Handle("/", authenticator.Middleware(api))

	server, err := createServer(routes(pool, origins, paymentHandler.Webhook, paymentHandler.MembershipPrices, articlesHandler.Articles, liveHandler.Status, editorMCPRoutes, apiRoot))
	if err != nil {
		return fmt.Errorf("server creation: %w", err)
	}

	return runServer(server)
}

// logPoolStatsPeriodically logs the database connection pool's stats on a
// fixed interval for the life of the process. It never stops itself; the
// process exiting is what stops it, which is fine for a log line with no
// resource to release.
func logPoolStatsPeriodically(pool *pgxpool.Pool) {
	ticker := time.NewTicker(5 * time.Minute)
	defer ticker.Stop()
	for range ticker.C {
		db.LogPoolStats(pool)
	}
}

func bridgePhotos() listings.Photos {
	photos := listings.NewBridgePhotos(listings.BridgeConfigFromEnv())
	if photos == nil {
		return nil
	}
	return photos
}

func allowedOrigins() ([]string, error) {
	var origins []string
	if err := json.Unmarshal([]byte(os.Getenv("ALLOWED_ORIGINS")), &origins); err != nil {
		return nil, err
	}
	return origins, nil
}

func newEditorMCPRoutes(clerkConfig auth.ClerkConfig, store articles.EditorialStore, editors *articles.Editors) (map[string]http.Handler, error) {
	config, err := editormcp.ConfigFromEnv(os.Getenv)
	if errors.Is(err, editormcp.ErrMCPNotConfigured) {
		slog.Info("Editor MCP disabled", "reason", err.Error())
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	verifier, err := auth.NewClerkOAuthVerifier(clerkConfig)
	if err != nil {
		return nil, err
	}
	tools := editormcp.NewArticleToolsService(articles.NewEditorialService(store), config.SiteURL)
	pictures, err := uploads.NewImageMirrorFromEnv()
	switch {
	case errors.Is(err, uploads.ErrUploadsNotConfigured):
		slog.Info("Editor MCP pictures need S3 storage, which is not configured", "reason", err.Error())
	case err != nil:
		return nil, fmt.Errorf("editor mcp picture storage: %w", err)
	default:
		tools = tools.WithPictures(pictures)
	}
	handler := editormcp.NewHTTPHandler(config, tools, verifier, editors)
	resource, err := url.Parse(config.ResourceURL)
	if err != nil {
		return nil, fmt.Errorf("mcp resource url: %w", err)
	}
	metadata, err := url.Parse(editormcp.ResourceMetadataURL(config.ResourceURL))
	if err != nil {
		return nil, fmt.Errorf("mcp resource metadata url: %w", err)
	}
	slog.Info("Editor MCP enabled", "resource", config.ResourceURL, "authorization_server", config.AuthorizationServer)
	mounted := map[string]http.Handler{
		"/.well-known/oauth-protected-resource": http.HandlerFunc(handler.ProtectedResource),
	}
	mounted[metadata.Path] = http.HandlerFunc(handler.ProtectedResource)
	mounted[resource.Path] = http.HandlerFunc(handler.ServeMCP)
	return mounted, nil
}
