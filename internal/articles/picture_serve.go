package articles

import (
	"context"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"regexp"

	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

var articlePictureKey = regexp.MustCompile(`^[0-9a-f-]{36}/[0-9a-f]{16}\.(jpg|png|webp)$`)

type ArticleImageReader interface {
	GetObject(ctx context.Context, key string) (io.ReadCloser, uploads.ContentType, error)
}

func (handler *HTTPHandler) EnableArticleImages(reader ArticleImageReader) {
	handler.images = reader
}

func (handler *HTTPHandler) ArticlePicture(w http.ResponseWriter, r *http.Request) {
	path := r.PathValue("path")
	if handler.images == nil || !articlePictureKey.MatchString(path) {
		http.NotFound(w, r)
		return
	}
	body, contentType, err := handler.images.GetObject(r.Context(), "articles/"+path)
	if errors.Is(err, uploads.ErrImageNotFound) {
		http.NotFound(w, r)
		return
	}
	if err != nil {
		slog.Error("Read article picture", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not load picture")
		return
	}
	defer func() { _ = body.Close() }()
	w.Header().Set("Content-Type", string(contentType))
	w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
	_, _ = io.Copy(w, body)
}
