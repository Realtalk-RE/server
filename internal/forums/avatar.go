package forums

import (
	"encoding/base64"
	"encoding/json"
	"math/rand/v2"
	"net/url"
	"strconv"
	"strings"
)

const (
	DefaultAvatarCount   = 1248
	defaultAvatarPrefix  = "avatar:"
	placeholderPhotoHost = "img.clerk.com"
)

func DefaultAvatarToken(index int) string {
	return defaultAvatarPrefix + strconv.Itoa(index)
}

func validDefaultAvatar(raw string) bool {
	digits, ok := strings.CutPrefix(raw, defaultAvatarPrefix)
	if !ok || digits == "" || len(digits) > 4 || (len(digits) > 1 && digits[0] == '0') {
		return false
	}
	index, err := strconv.Atoi(digits)
	return err == nil && index >= 0 && index < DefaultAvatarCount
}

func isPlaceholderPhoto(raw string) bool {
	parsed, err := url.Parse(raw)
	if err != nil || parsed.Host != placeholderPhotoHost {
		return false
	}
	segment := strings.SplitN(strings.TrimPrefix(parsed.Path, "/"), "/", 2)[0]
	decoded, err := base64.RawURLEncoding.DecodeString(strings.TrimRight(segment, "="))
	if err != nil {
		return false
	}
	var payload struct {
		Type string `json:"type"`
	}
	return json.Unmarshal(decoded, &payload) == nil && payload.Type == "default"
}

func randomDefaultAvatarIndex(n int) int {
	return rand.IntN(n)
}
