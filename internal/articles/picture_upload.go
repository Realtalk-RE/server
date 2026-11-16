package articles

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"mime/multipart"
	"net/http"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

const (
	pictureFieldName       = "image"
	maxPictureRequestBytes = uploads.MaxMirroredImageBytes + (1 << 20)
)

var (
	errNoPictureField  = errors.New("no picture field")
	errPictureTooLarge = errors.New("picture too large")
)

type PictureStore interface {
	StoreUpload(ctx context.Context, articleID uuid.UUID, body []byte) (string, error)
}

func (handler *HTTPHandler) EnablePictures(pictures PictureStore) {
	handler.pictures = pictures
}

func (handler *HTTPHandler) PictureUpload(w http.ResponseWriter, r *http.Request) {
	if !handler.isReviewer(r) {
		writeArticlesError(w, http.StatusForbidden, "not an editor")
		return
	}
	if handler.pictures == nil {
		writeArticlesError(w, http.StatusServiceUnavailable, "picture storage is not set up")
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, maxPictureRequestBytes)
	reader, err := r.MultipartReader()
	if err != nil {
		writeArticlesError(w, http.StatusBadRequest, "send the picture as multipart form data")
		return
	}
	picture, err := readPictureField(reader)
	if err != nil {
		writePictureError(w, err)
		return
	}
	link, err := handler.pictures.StoreUpload(r.Context(), uuid.New(), picture)
	if err != nil {
		writePictureError(w, err)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.NewEncoder(w).Encode(map[string]string{"url": link})
}

func readPictureField(reader *multipart.Reader) ([]byte, error) {
	for {
		part, err := reader.NextPart()
		if errors.Is(err, io.EOF) {
			return nil, errNoPictureField
		}
		if err != nil {
			return nil, err
		}
		if part.FormName() != pictureFieldName {
			continue
		}
		picture, err := io.ReadAll(io.LimitReader(part, int64(uploads.MaxMirroredImageBytes)+1))
		if err != nil {
			return nil, err
		}
		if int64(len(picture)) > uploads.MaxMirroredImageBytes {
			return nil, errPictureTooLarge
		}
		return picture, nil
	}
}

func writePictureError(w http.ResponseWriter, err error) {
	var rejected uploads.PictureRejectedError
	var tooLarge *http.MaxBytesError
	switch {
	case errors.Is(err, errPictureTooLarge), errors.As(err, &tooLarge):
		writeArticlesError(w, http.StatusRequestEntityTooLarge, "the picture is larger than 10 MB")
	case errors.Is(err, errNoPictureField):
		writeArticlesError(w, http.StatusBadRequest, `add the picture as the "image" field`)
	case errors.As(err, &rejected):
		writeArticlesError(w, http.StatusBadRequest, rejected.Reason)
	default:
		slog.Error("Store uploaded picture", "error", err)
		writeArticlesError(w, http.StatusInternalServerError, "could not store the picture")
	}
}
