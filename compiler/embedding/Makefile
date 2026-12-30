# Optional embedding library. Building the compiler itself never needs C++.
OUT := _build
WORKER := $(OUT)/terlan-eval
LIB := $(OUT)/libterlan.so.1
TERLC ?= ../../bin/terlc
SOURCES := $(shell find src ../frontend/src ../vm/src ../../std -name '*.terl')
WARN := -Wall -Wextra -Werror
LINK := -L$(OUT) -lterlan -Wl,-rpath,'$$ORIGIN'

.PHONY: all check
all: $(WORKER) $(OUT)/libterlan.so

$(OUT):
	mkdir -p $@

$(WORKER): $(SOURCES) $(TERLC) | $(OUT)
	$(TERLC) --build --target linux-x86_64-host --std ../../std $@.new ../frontend/src ../vm/src src
	mv $@.new $@

$(LIB): Makefile terlan.cpp arguments.hpp worker.hpp result.hpp include/terlan.h exports.map | $(OUT)
	$(CXX) $(CXXFLAGS) $(WARN) -std=c++17 -Iinclude -fPIC -shared -Wl,-soname,libterlan.so.1 -Wl,--version-script=exports.map terlan.cpp -o $@

$(OUT)/libterlan.so: $(LIB)
	ln -sfn libterlan.so.1 $@

$(OUT)/library $(OUT)/direct $(OUT)/host $(OUT)/calls $(OUT)/resident: $(OUT)/%: tests/%.c Makefile include/terlan.h $(OUT)/libterlan.so
	$(CC) $(CFLAGS) $(WARN) -UNDEBUG -std=c11 -Iinclude $< $(LINK) -o $@

$(OUT)/interrupt: tests/interrupt.cpp Makefile include/terlan.h $(OUT)/libterlan.so
	$(CXX) $(CXXFLAGS) $(WARN) -UNDEBUG -std=c++17 -Iinclude $< $(LINK) -pthread -o $@

check: all chart check-exports $(OUT)/direct $(OUT)/resident $(OUT)/Image.bin $(OUT)/calls $(OUT)/host $(OUT)/interrupt $(OUT)/session-check
	$(OUT)/session-check
	$(OUT)/host $(WORKER) ../../std
	$(OUT)/calls $(WORKER) ../../std
	$(OUT)/direct $(WORKER) ../../std
	$(OUT)/resident $(WORKER) ../../std $(OUT)/Image.bin
	$(OUT)/interrupt $(WORKER) ../../std

$(OUT)/session-check: tests/Session.terls $(SOURCES) $(TERLC) | $(OUT)
	$(TERLC) --build --target linux-x86_64-host --std ../../std $@.new ../frontend/src ../vm/src src/embedding/Session.terl src/embedding/Arguments.terl $<
	mv $@.new $@

$(OUT)/chart: examples/chart.c include/terlan.h $(OUT)/libterlan.so
	$(CC) $(CFLAGS) $(WARN) -std=c11 -Iinclude $< $(LINK) -o $@

.PHONY: chart
chart: $(OUT)/chart $(WORKER)
	$(OUT)/chart $(WORKER) ../../std 42,75 < examples/Chart.terls > $(OUT)/chart.svg
	grep -Fq "x='14' y='58' width='28' height='42'" $(OUT)/chart.svg
	grep -Fq "x='58' y='25' width='28' height='75'" $(OUT)/chart.svg

$(OUT)/Image.bin: tests/Image.terl $(TERLC) | $(OUT)
	$(TERLC) --build --std ../../std $@.new $<
	mv $@.new $@

STOCK_EXPORTS := --export inventory.Stock.reorder --export inventory.Stock.label
TEST_EXPORTS := --export test.Scalars.echo --export test.Scalars.enabled --export test.Scalars.rate --export test.Scalars.divide

$(OUT)/Exports.tlib: examples/Stock.terl tests/Scalars.terl Makefile $(TERLC) | $(OUT)
	$(TERLC) --build --std ../../std $(STOCK_EXPORTS) $(TEST_EXPORTS) $@.new examples/Stock.terl tests/Scalars.terl
	mv $@.new $@

.PHONY: check-exports
check-exports: $(WORKER) $(OUT)/library $(OUT)/Exports.tlib
	$(OUT)/library $(WORKER) ../../std $(OUT)/Exports.tlib
	bash tests/exports.sh $(TERLC)
