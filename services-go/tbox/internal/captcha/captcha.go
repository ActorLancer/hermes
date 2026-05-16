package captcha

import (
	"bytes"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

// SolveResult holds the OCR result.
type SolveResult struct {
	Code string `json:"code" yaml:"code"`
}

// Solver invokes the Python OCR script.
type Solver struct {
	pythonPath string
	scriptPath string
}

// NewSolver resolves absolute paths for the Python venv and OCR script.
func NewSolver() (*Solver, error) {
	scriptPath := resolveScriptPath()
	if scriptPath == "" {
		return nil, fmt.Errorf("captcha_ocr/main.py not found")
	}

	// The venv is at captcha_ocr/.venv/bin/python
	venvPython := filepath.Join(filepath.Dir(scriptPath), ".venv", "bin", "python")
	if _, err := os.Stat(venvPython); err != nil {
		return nil, fmt.Errorf("python venv not found at %s: %w", venvPython, err)
	}

	return &Solver{
		pythonPath: venvPython,
		scriptPath: scriptPath,
	}, nil
}

func resolveScriptPath() string {
	var candidates []string

	if exePath, err := os.Executable(); err == nil {
		exeDir := filepath.Dir(exePath)
		candidates = append(candidates,
			filepath.Join(exeDir, "captcha_ocr", "main.py"),
			filepath.Join(exeDir, "..", "captcha_ocr", "main.py"),
		)
	}

	if wd, err := os.Getwd(); err == nil {
		candidates = append(candidates, walkUpForScript(wd))
	}

	for _, candidate := range candidates {
		if candidate == "" {
			continue
		}
		absPath, err := filepath.Abs(candidate)
		if err != nil {
			continue
		}
		if _, err := os.Stat(absPath); err == nil {
			return absPath
		}
	}
	return ""
}

func walkUpForScript(dir string) string {
	for {
		candidate := filepath.Join(dir, "captcha_ocr", "main.py")
		if _, err := os.Stat(candidate); err == nil {
			return candidate
		}
		parent := filepath.Dir(dir)
		if parent == dir {
			return ""
		}
		dir = parent
	}
}

// SolveImage runs OCR on a PNG image file.
func (s *Solver) SolveImage(imagePath string) (*SolveResult, error) {
	return s.run("--image", imagePath)
}

// SolveBase64 runs OCR on a base64-encoded PNG image.
func (s *Solver) SolveBase64(b64 string) (*SolveResult, error) {
	return s.run("--base64", b64)
}

func (s *Solver) run(args ...string) (*SolveResult, error) {
	allArgs := append([]string{s.scriptPath}, args...)
	cmd := exec.Command(s.pythonPath, allArgs...)

	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr

	err := cmd.Run()

	// Tesseract can produce noisy stderr (lib logs), only treat as error
	// when stdout is empty and exit code is non-zero.
	digits := strings.TrimSpace(stdout.String())

	if err != nil {
		if digits == "" {
			errMsg := strings.TrimSpace(stderr.String())
			if errMsg == "" {
				errMsg = err.Error()
			}
			return nil, fmt.Errorf("ocr failed: %s", errMsg)
		}
		// Exit code non-zero but stdout has digits — treat as success
		// (tesseract sometimes exits 0 with warnings on stderr, or non-zero
		//  with valid stdout on partial success).
	}

	if digits == "" {
		return nil, fmt.Errorf("no digits found in image")
	}

	return &SolveResult{Code: digits}, nil
}
