package listings

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"sort"
	"strings"
	"time"
)

const (
	bridgeBaseURL    = "https://api.bridgedataoutput.com/api/v2/OData"
	bridgeTimeout    = 8 * time.Second
	maxBridgeBytes   = 1 << 20
	bridgeHostSuffix = "bridgedataoutput.com"
)

type Photos interface {
	FindPhoto(ctx context.Context, street, zipCode string) (string, error)
}

type BridgeConfig struct {
	Token      string
	Dataset    string
	PhotoHosts []string
}

func BridgeConfigFromEnv() BridgeConfig {
	var hosts []string
	for _, host := range strings.Split(os.Getenv("BRIDGE_PHOTO_HOSTS"), ",") {
		if host = strings.ToLower(strings.TrimSpace(host)); host != "" {
			hosts = append(hosts, host)
		}
	}
	return BridgeConfig{
		Token:      strings.TrimSpace(os.Getenv("BRIDGE_SERVER_TOKEN")),
		Dataset:    strings.TrimSpace(os.Getenv("BRIDGE_DATASET_ID")),
		PhotoHosts: hosts,
	}
}

type BridgePhotos struct {
	token      string
	dataset    string
	baseURL    string
	httpClient *http.Client
}

func NewBridgePhotos(cfg BridgeConfig) *BridgePhotos {
	if cfg.Token == "" || cfg.Dataset == "" {
		return nil
	}
	AllowImageHosts(append([]string{bridgeHostSuffix}, cfg.PhotoHosts...)...)
	return &BridgePhotos{
		token:      cfg.Token,
		dataset:    cfg.Dataset,
		baseURL:    bridgeBaseURL,
		httpClient: &http.Client{Timeout: bridgeTimeout},
	}
}

type bridgeMedia struct {
	MediaURL         string `json:"MediaURL"`
	Order            int    `json:"Order"`
	PreferredPhotoYN bool   `json:"PreferredPhotoYN"`
	MediaCategory    string `json:"MediaCategory"`
}

type bridgeProperties struct {
	Value []struct {
		Media []bridgeMedia `json:"Media"`
	} `json:"value"`
}

func (photos *BridgePhotos) FindPhoto(ctx context.Context, street, zipCode string) (string, error) {
	street = strings.TrimSpace(street)
	if street == "" {
		return "", errImageNotOffered
	}
	filter := "startswith(UnparsedAddress," + odataString(street) + ")"
	if zipCode != "" {
		filter += " and PostalCode eq " + odataString(zipCode)
	}
	query := url.Values{}
	query.Set("$filter", filter)
	query.Set("$select", "ListingKey")
	query.Set("$expand", "Media")
	query.Set("$top", "1")
	endpoint := fmt.Sprintf("%s/%s/Property?%s", photos.baseURL, url.PathEscape(photos.dataset), query.Encode())

	request, err := http.NewRequestWithContext(ctx, http.MethodGet, endpoint, nil)
	if err != nil {
		return "", err
	}
	request.Header.Set("Authorization", "Bearer "+photos.token)
	request.Header.Set("Accept", "application/json")
	response, err := photos.httpClient.Do(request)
	if err != nil {
		return "", err
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return "", fmt.Errorf("bridge property photos: unexpected status %d", response.StatusCode)
	}
	var found bridgeProperties
	if err := json.NewDecoder(io.LimitReader(response.Body, maxBridgeBytes)).Decode(&found); err != nil {
		return "", err
	}
	if len(found.Value) == 0 {
		return "", errImageNotOffered
	}
	image := bestPhoto(found.Value[0].Media)
	if checkImageURL(image) != nil || image == "" {
		return "", errImageNotOffered
	}
	return image, nil
}

func bestPhoto(media []bridgeMedia) string {
	var candidates []bridgeMedia
	for _, item := range media {
		if item.MediaURL != "" && (item.MediaCategory == "" || strings.EqualFold(item.MediaCategory, "Photo")) {
			candidates = append(candidates, item)
		}
	}
	if len(candidates) == 0 {
		return ""
	}
	sort.SliceStable(candidates, func(i, j int) bool {
		if candidates[i].PreferredPhotoYN != candidates[j].PreferredPhotoYN {
			return candidates[i].PreferredPhotoYN
		}
		return candidates[i].Order < candidates[j].Order
	})
	return candidates[0].MediaURL
}

func odataString(value string) string {
	return "'" + strings.ReplaceAll(value, "'", "''") + "'"
}
