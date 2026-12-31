BLOOD ?= blood
PYTHON ?= uv run --no-project --python ">=3.10" --with pyyaml==6.0.5 python
BROWSER_PYTHON ?= uv run --no-project --python 3.13 --with pyyaml==6.0.5 --with playwright==1.60.0 python
PORT ?= 49175

.PHONY: run engine check browser
run: engine ui.wasm
	$(PYTHON) bridge.py --port $(PORT)

engine:
	cd .. && cargo build --release --locked --target-dir target

ui.wasm: $(wildcard *.blood)
	$(BLOOD) build studio --target wasm32-unknown-unknown --emit cdylib -o $@

check: engine ui.wasm
	$(BLOOD) check
	$(BLOOD) lint
	env -u BLOOD_CC $(BLOOD) test
	for file in *.js; do node --check "$$file" || exit 1; done
	node --test *.mjs
	$(PYTHON) -m unittest test_bridge test_series test_trace_import test_study test_study_control test_study_graph test_motion test_failure_window

browser: check
	$(BROWSER_PYTHON) -m unittest test_browser test_authoring
