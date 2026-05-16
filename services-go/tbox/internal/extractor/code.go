package extractor

import (
	"regexp"
	"strings"
)

// defaultPatterns are applied in order to find a verification code.
// Patterns use word boundaries (\b) to avoid matching substrings of longer numbers/words.
var defaultPatterns = []*regexp.Regexp{
	regexp.MustCompile(`\b\d{6}\b`),     // 6-digit numeric (most common)
	regexp.MustCompile(`\b\d{4,8}\b`),   // 4-8 digit numeric
	regexp.MustCompile(`\b[A-Z0-9]{6}\b`), // 6-char uppercase alphanumeric (no lowercase, avoids words)
}

// Code represents the extracted verification code result.
type Code struct {
	Code    string `json:"code" yaml:"code"`
	Pattern string `json:"pattern" yaml:"pattern"`
	Source  string `json:"source" yaml:"source"` // "body" or "subject"
}

// Extract scans the text for a verification code using default patterns.
func Extract(body, subject string) (*Code, error) {
	return ExtractWithPattern(body, subject, "")
}

// ExtractWithPattern scans for a verification code. If customPattern is non-empty,
// it is used as a regex; otherwise default patterns are tried.
func ExtractWithPattern(body, subject string, customPattern string) (*Code, error) {
	var patterns []*regexp.Regexp

	if customPattern != "" {
		re, err := regexp.Compile(customPattern)
		if err != nil {
			return nil, err
		}
		patterns = []*regexp.Regexp{re}
	} else {
		patterns = defaultPatterns
	}

	// Search in body first, then subject.
	for _, text := range []string{body, subject} {
		if text == "" {
			continue
		}
		for _, pat := range patterns {
			matches := pat.FindAllString(text, -1)
			for _, match := range matches {
				if isFalsePositive(match) {
					continue
				}
				source := "body"
				if text == subject {
					source = "subject"
				}
				return &Code{
					Code:    match,
					Pattern: pat.String(),
					Source:  source,
				}, nil
			}
		}
	}

	return nil, nil
}

// isFalsePositive filters matches that are clearly not verification codes.
func isFalsePositive(s string) bool {
	// Dates like 202305 are filtered: too large for typical verification codes.
	if len(s) == 6 {
		if strings.HasPrefix(s, "202") || strings.HasPrefix(s, "201") || strings.HasPrefix(s, "203") {
			return true
		}
	}
	return false
}
