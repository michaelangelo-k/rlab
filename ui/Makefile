BLOOD ?= blood
PYTHON ?= uv run --no-project --python ">=3.10" --with pyyaml==6.0.5 python
PORT ?= 49175

.PHONY: run engine check browser billion grandstand
run: engine ui.wasm
	$(PYTHON) bridge.py --port $(PORT)

billion: engine ui.wasm
	$(PYTHON) bridge.py --port $(PORT) --broadcast

# Save once. Start subsequent sessions directly from the trusted recordings.
GRANDSTAND ?= Grandstand
grandstand: engine ui.wasm
	$(PYTHON) save_grandstand.py "$(GRANDSTAND)"
	$(PYTHON) bridge.py --port $(PORT) "$(GRANDSTAND)"/*.rlab

engine:
	cd .. && cargo build --release --locked --target-dir target

ui.wasm: $(wildcard *.blood)
	$(BLOOD) build studio --target wasm32-unknown-unknown --emit cdylib -o $@

check: engine ui.wasm
	$(BLOOD) check
	$(BLOOD) lint
	$(BLOOD) test
	for file in *.js; do node --check "$$file" || exit 1; done
	node --test *.mjs
	$(PYTHON) -m unittest test_bridge test_broadcast test_series test_trace_import test_study test_study_control test_study_graph test_motion test_cascade test_backpressure test_failure_window test_grandstand

browser: check
	$(PYTHON) -m unittest test_browser test_explore test_exchange test_authoring test_grandstand_browser
