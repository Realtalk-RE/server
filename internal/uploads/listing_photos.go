package uploads

import (
	"bytes"
	"context"
	"fmt"
	"image"
	"image/color"
	"image/jpeg"
	_ "image/png"
	"net/url"

	"github.com/google/uuid"
)

const (
	ListingPhotoMaxWidth    = 1200
	listingPhotoJPEGQuality = 80
)

var listingPhotoFolder = uuid.MustParse("00000000-0000-4000-8000-0000000000a1")

func (mirror *ImageMirror) PublicBase() string {
	return mirror.objects.PublicURL("")
}

func (mirror *ImageMirror) PublicHost() string {
	parsed, err := url.Parse(mirror.PublicBase())
	if err != nil {
		return ""
	}
	return parsed.Hostname()
}

func (mirror *ImageMirror) MirrorListingPhoto(ctx context.Context, sourceURL string) (string, error) {
	body, _, err := mirror.download(ctx, sourceURL)
	if err != nil {
		return "", err
	}
	compressed, err := compressListingPhoto(body)
	if err != nil {
		return "", err
	}
	return mirror.store(ctx, listingPhotoFolder, compressed, ContentTypeJPEG)
}

func compressListingPhoto(body []byte) ([]byte, error) {
	source, _, err := image.Decode(bytes.NewReader(body))
	if err != nil {
		return nil, PictureRejectedError{Reason: "the photo could not be decoded"}
	}
	var out bytes.Buffer
	options := &jpeg.Options{Quality: listingPhotoJPEGQuality}
	if err := jpeg.Encode(&out, shrinkToWidth(source, ListingPhotoMaxWidth), options); err != nil {
		return nil, fmt.Errorf("encode listing photo: %w", err)
	}
	return out.Bytes(), nil
}

func shrinkToWidth(source image.Image, maxWidth int) image.Image {
	bounds := source.Bounds()
	width, height := bounds.Dx(), bounds.Dy()
	if width <= maxWidth {
		return flatten(source)
	}
	targetHeight := max(1, height*maxWidth/width)
	target := image.NewRGBA(image.Rect(0, 0, maxWidth, targetHeight))
	for y := 0; y < targetHeight; y++ {
		top := bounds.Min.Y + y*height/targetHeight
		bottom := max(top+1, bounds.Min.Y+(y+1)*height/targetHeight)
		for x := 0; x < maxWidth; x++ {
			left := bounds.Min.X + x*width/maxWidth
			right := max(left+1, bounds.Min.X+(x+1)*width/maxWidth)
			target.SetRGBA(x, y, averageBlock(source, left, top, right, bottom))
		}
	}
	return target
}

func flatten(source image.Image) image.Image {
	bounds := source.Bounds()
	target := image.NewRGBA(image.Rect(0, 0, bounds.Dx(), bounds.Dy()))
	for y := 0; y < bounds.Dy(); y++ {
		for x := 0; x < bounds.Dx(); x++ {
			target.SetRGBA(x, y, averageBlock(source, bounds.Min.X+x, bounds.Min.Y+y, bounds.Min.X+x+1, bounds.Min.Y+y+1))
		}
	}
	return target
}

func averageBlock(source image.Image, left, top, right, bottom int) color.RGBA {
	var red, green, blue, count uint32
	for y := top; y < bottom; y++ {
		for x := left; x < right; x++ {
			r, g, b, a := source.At(x, y).RGBA()
			red += (r + (0xffff - a)) >> 8
			green += (g + (0xffff - a)) >> 8
			blue += (b + (0xffff - a)) >> 8
			count++
		}
	}
	return color.RGBA{R: uint8(red / count), G: uint8(green / count), B: uint8(blue / count), A: 0xff}
}
