package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"path"
	"strings"
	"syscall"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/middleware"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
	"github.com/go-chi/cors"
)

type databasePinger interface {
	Ping(context.Context) error
}

func createServer(handler http.Handler) (*http.Server, error) {
	port := os.Getenv("PORT")
	if port == "" {
		port = "8080"
	}

	return &http.Server{
		Addr:              ":" + port,
		Handler:           handler,
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      30 * time.Second,
		IdleTimeout:       60 * time.Second,
		MaxHeaderBytes:    1 << 20,
	}, nil
}

func runServer(server *http.Server) error {
	slog.Info("Starting server", "address", server.Addr)

	ctx, stop := signal.NotifyContext(
		context.Background(),
		os.Interrupt,
		syscall.SIGTERM,
	)
	defer stop()

	done := make(chan error, 1)
	go func() {
		done <- server.ListenAndServe()
	}()

	select {
	case err := <-done:
		if errors.Is(err, http.ErrServerClosed) {
			return nil
		}
		return err
	case <-ctx.Done():
		slog.Info("Shutting down...")
	}

	stop()

	shutdownCtx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()

	if err := server.Shutdown(shutdownCtx); err != nil {
		return err
	}

	if err := <-done; !errors.Is(err, http.ErrServerClosed) {
		return err
	}

	slog.Info("Server stopped gracefully")
	return nil
}

// routes builds the top-level handler. stripeWebhook, if non-nil, is
// mounted unauthenticated: Stripe calls it directly, with no Clerk session,
// proving itself with a Stripe-Signature header instead. Go's ServeMux
// resolves it ahead of the broader protected "/api/v1/" pattern because it
// is the more specific match, regardless of registration order.
func routes(database databasePinger, origins []string, stripeWebhook, membershipPrices, articlesFeed, liveStatus http.HandlerFunc, ownAuthRoutes map[string]http.Handler, protected ...http.Handler) http.Handler {
	mux := http.NewServeMux()
	for pattern, handler := range ownAuthRoutes {
		mux.Handle(pattern, handler)
	}
	mux.HandleFunc("GET /health", health)
	mux.HandleFunc("GET /ready", ready(database))
	if stripeWebhook != nil {
		mux.HandleFunc("POST /api/v1/stripe/webhook", stripeWebhook)
	}
	if membershipPrices != nil {
		mux.HandleFunc("GET /api/v1/membership/prices", membershipPrices)
	}
	if articlesFeed != nil {
		mux.HandleFunc("GET /api/v1/articles", articlesFeed)
	}
	// Public: the masthead's live banner asks this signed out too.
	if liveStatus != nil {
		mux.HandleFunc("GET /api/v1/live", liveStatus)
	}
	if len(protected) > 0 && protected[0] != nil {
		mux.Handle("/api/v1/", protected[0])
	}

	corsHandler := cors.Handler(cors.Options{
		AllowedOrigins: origins,
		AllowedMethods: []string{
			"GET", "POST", "PUT", "PATCH", "DELETE", "OPTIONS",
		},
		AllowedHeaders: []string{
			"Authorization", "Content-Type",
		},
		AllowCredentials: false,
	})(mux)

	return middleware.Recover(
		middleware.SecurityHeaders(
			middleware.RequireHTTPS(
				rateLimited(corsHandler),
			),
		),
	)
}

func rateLimited(next http.Handler) http.Handler {
	api := middleware.RateLimit(middleware.DefaultRateLimiterConfig())(next)
	images := middleware.RateLimit(middleware.CachedImageRateLimiterConfig())(next)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if isArticleImageRead(r) {
			images.ServeHTTP(w, r)
			return
		}
		api.ServeHTTP(w, r)
	})
}

func isArticleImageRead(r *http.Request) bool {
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		return false
	}
	return strings.HasPrefix(path.Clean(r.URL.EscapedPath()), uploads.ArticleImageRoute+"/")
}

func health(w http.ResponseWriter, r *http.Request) {
	w.WriteHeader(http.StatusOK)
	if _, err := w.Write([]byte("OK")); err != nil {
		slog.Error("Server did not respond", "error", err)
		return
	}
	slog.Debug("Server is healthy")
}

func ready(database databasePinger) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		ctx, cancel := context.WithTimeout(r.Context(), 2*time.Second)
		defer cancel()

		if err := database.Ping(ctx); err != nil {
			slog.Error("Database readiness check failed", "error", err)
			http.Error(w, "NOT READY", http.StatusServiceUnavailable)
			return
		}

		w.WriteHeader(http.StatusOK)
		_, _ = w.Write([]byte("READY"))
	}
}
