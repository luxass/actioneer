_default:
  @just --list

check:
  blood check

lint:
  blood lint

build:
  blood build -o actioneer

# Process tests run this build from a temporary working directory.
test: build
  blood test --engine native

ci: check lint test
