package extractor

import (
	"testing"
)

func TestExtractSixDigitCode(t *testing.T) {
	body := "Your verification code is 123456. Please enter it."
	code, err := Extract(body, "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Fatal("expected code, got nil")
	}
	if code.Code != "123456" {
		t.Errorf("expected 123456, got %s", code.Code)
	}
	if code.Source != "body" {
		t.Errorf("expected body source, got %s", code.Source)
	}
}

func TestExtractFromSubject(t *testing.T) {
	subject := "654321 is your login code"
	code, err := Extract("", subject)
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Fatal("expected code, got nil")
	}
	if code.Code != "654321" {
		t.Errorf("expected 654321, got %s", code.Code)
	}
	if code.Source != "subject" {
		t.Errorf("expected subject source, got %s", code.Source)
	}
}

func TestExtractPreferBodyOverSubject(t *testing.T) {
	body := "Code: 111111"
	subject := "Code: 222222"
	code, err := Extract(body, subject)
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Fatal("expected code, got nil")
	}
	if code.Code != "111111" {
		t.Errorf("expected body code 111111, got %s", code.Code)
	}
}

func TestExtractNoCode(t *testing.T) {
	code, err := Extract("No code here", "Neither here")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code != nil {
		t.Errorf("expected nil, got %s", code.Code)
	}
}

func TestExtractCustomPattern(t *testing.T) {
	body := "Your code: ABC-123-XYZ"
	code, err := ExtractWithPattern(body, "", `[A-Z]{3}-\d{3}-[A-Z]{3}`)
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Fatal("expected code, got nil")
	}
	if code.Code != "ABC-123-XYZ" {
		t.Errorf("expected ABC-123-XYZ, got %s", code.Code)
	}
}

func TestExtractInvalidPattern(t *testing.T) {
	_, err := ExtractWithPattern("test", "", `[invalid`)
	if err == nil {
		t.Error("expected error for invalid regex")
	}
}

func TestExtractFalsePositives(t *testing.T) {
	// Dates should be filtered
	code, err := Extract("Your year is 202305", "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code != nil {
		t.Errorf("date 202305 should be filtered, got %s", code.Code)
	}

	// All same digit is kept — even 000000 could be a real code.
	code, err = Extract("Code: 000000", "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Error("000000 should be considered a valid code")
	}

	// Long digit strings don't have word boundaries — no match expected.
	code, err = Extract("Code: 1234567890123", "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code != nil {
		t.Errorf("long digit string without word boundaries should not match, got %s", code.Code)
	}
}

func TestExtractFourDigitCode(t *testing.T) {
	body := "Code: 7890"
	code, err := Extract(body, "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code == nil {
		t.Fatal("expected 4-digit code, got nil")
	}
	if code.Code != "7890" {
		t.Errorf("expected 7890, got %s", code.Code)
	}
}

func TestExtractEmptyInput(t *testing.T) {
	code, err := Extract("", "")
	if err != nil {
		t.Fatalf("extract error: %v", err)
	}
	if code != nil {
		t.Errorf("expected nil for empty input, got %s", code.Code)
	}
}
