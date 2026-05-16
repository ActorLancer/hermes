"""CAPTCHA OCR: extract numeric digits from an image.

Input: PNG image file (--image) or base64-encoded PNG (--base64).
Output: digits only, printed to stdout.
"""

import argparse
import base64
import re
import sys
import tempfile
from pathlib import Path

import cv2
import pytesseract


def preprocess(img):
    """Convert BGR image to binary thresholded for OCR."""
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    gray = cv2.resize(gray, None, fx=4, fy=4, interpolation=cv2.INTER_CUBIC)
    _, thresh = cv2.threshold(gray, 150, 255, cv2.THRESH_BINARY)
    thresh = cv2.medianBlur(thresh, 3)
    return thresh


def ocr_digits(img) -> str:
    """Run Tesseract with digit whitelist, return only digits."""
    processed = preprocess(img)
    config = r"--oem 3 --psm 8 -c tessedit_char_whitelist=0123456789"
    text = pytesseract.image_to_string(processed, config=config)
    return re.sub(r"\D", "", text)


def solve_from_path(image_path: str) -> str:
    img = cv2.imread(image_path)
    if img is None:
        raise ValueError(f"cannot read image from {image_path}")
    return ocr_digits(img)


def solve_from_base64(b64: str) -> str:
    data = base64.b64decode(b64)
    with tempfile.NamedTemporaryFile(suffix=".png", delete=False) as f:
        f.write(data)
        tmp_path = f.name
    try:
        return solve_from_path(tmp_path)
    finally:
        Path(tmp_path).unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description="CAPTCHA OCR solver")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--image", help="Path to PNG image file")
    group.add_argument("--base64", help="Base64-encoded PNG image")
    args = parser.parse_args()

    try:
        if args.image:
            digits = solve_from_path(args.image)
        else:
            digits = solve_from_base64(args.base64)

        if not digits:
            print("", file=sys.stderr)
            sys.exit(2)

        print(digits)
    except Exception as e:
        print(str(e), file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
