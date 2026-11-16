package uploads

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
)

const maxUploadRequestBodyBytes = 1 << 10

type UploadCreator interface {
	CreateUpload(ctx context.Context, accountID uuid.UUID, request UploadRequest) (PresignedUpload, error)
}

type HTTPHandler struct {
	uploads UploadCreator
}

func NewHTTPHandler(uploads UploadCreator) *HTTPHandler {
	return &HTTPHandler{uploads: uploads}
}

func (handler *HTTPHandler) Create(w http.ResponseWriter, r *http.Request) {
	accountID, ok := accounts.UserID(r.Context())
	if !ok {
		writeUploadError(w, http.StatusUnauthorized, "authentication required")
		return
	}

	var request UploadRequest
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxUploadRequestBodyBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&request); err != nil {
		writeUploadError(w, http.StatusBadRequest, "invalid JSON request")
		return
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeUploadError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return
	}

	upload, err := handler.uploads.CreateUpload(r.Context(), accountID, request)
	if errors.Is(err, ErrInvalidUpload) {
		writeUploadError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err != nil {
		slog.Error("Create upload", "error", err)
		writeUploadError(w, http.StatusInternalServerError, "could not start upload")
		return
	}

	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(http.StatusCreated)
	_ = json.NewEncoder(w).Encode(upload)
}

func writeUploadError(w http.ResponseWriter, status int, message string) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(map[string]string{"error": message})
}
