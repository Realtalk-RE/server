package uploads

import (
	"bytes"
	"image"
	"image/color"
	"image/jpeg"
	"testing"
)

func solidJPEG(t *testing.T, width, height int) []byte {
	t.Helper()
	source := image.NewRGBA(image.Rect(0, 0, width, height))
	for y := 0; y < height; y++ {
		for x := 0; x < width; x++ {
			source.Set(x, y, color.RGBA{R: uint8(x), G: uint8(y), B: 90, A: 255})
		}
	}
	var out bytes.Buffer
	if err := jpeg.Encode(&out, source, &jpeg.Options{Quality: 100}); err != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

func TestCompressListingPhotoShrinksWidePhotosToMaxWidth(t *testing.T) {
	original := solidJPEG(t, 3000, 2000)
	compressed, err := compressListingPhoto(original)
	if err != nil {
		t.Fatal(err)
	}
	decoded, _, err := image.Decode(bytes.NewReader(compressed))
	if err != nil {
		t.Fatal(err)
	}
	if decoded.Bounds().Dx() != ListingPhotoMaxWidth || decoded.Bounds().Dy() != 800 {
		t.Fatalf("got %v", decoded.Bounds())
	}
	if len(compressed) >= len(original) {
		t.Fatalf("compressed %d bytes is not smaller than %d", len(compressed), len(original))
	}
}

func TestCompressListingPhotoKeepsSmallPhotoSize(t *testing.T) {
	compressed, err := compressListingPhoto(solidJPEG(t, 600, 400))
	if err != nil {
		t.Fatal(err)
	}
	decoded, _, _ := image.Decode(bytes.NewReader(compressed))
	if decoded.Bounds().Dx() != 600 {
		t.Fatalf("got %v", decoded.Bounds())
	}
}

func TestCompressListingPhotoRejectsNonImages(t *testing.T) {
	if _, err := compressListingPhoto([]byte("not an image")); err == nil {
		t.Fatal("expected an error")
	}
}
