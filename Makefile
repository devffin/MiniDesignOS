# MiniDesignOS build system (Linux / WSL / GitHub Actions)
# Windows: `make test` and `make kernel` work natively; `make iso`/`make qemu`
# delegate to WSL when needed (xorriso is required to build the ISO).

LIMINE_VERSION ?= 12.12.0
LIMINE_DIR ?= .limine
LIMINE_BIN := $(LIMINE_DIR)/limine-binary
LIMINE_TOOL := $(LIMINE_BIN)/limine
ISO_DIR ?= iso
ISO_NAME ?= MiniDesignOS.iso
SELFTEST_ISO_NAME ?= MiniDesignOS-selftest.iso
KERNEL_ELF := target/x86_64-unknown-none/release/kernel
QEMU_DISPLAY ?= gtk
QEMU_MEM ?= 512M

ifeq ($(OS),Windows_NT)
  PY := python
  QEMU := qemu-system-x86_64
  WSL := wsl
else
  PY := python3
  QEMU := qemu-system-x86_64
endif

VERSION := $(shell $(PY) -c "print(open('VERSION').read().strip())")
HOST_TARGET := $(shell $(PY) -c "import subprocess,re; o=subprocess.check_output(['rustc','-vV'],text=True); print(re.search(r'(?m)^host: (.+)$$',o).group(1).strip())")

.PHONY: all kernel limine iso selftest-iso test qemu clean

all: kernel iso

limine: $(LIMINE_TOOL)

$(LIMINE_TOOL):
ifeq ($(OS),Windows_NT)
	$(WSL) bash ./tools/fetch-limine.sh $(LIMINE_VERSION) $(LIMINE_DIR)
else
	bash ./tools/fetch-limine.sh $(LIMINE_VERSION) $(LIMINE_DIR)
endif

kernel:
	cargo +nightly build --release --target x86_64-unknown-none -Zbuild-std=core,alloc,compiler_builtins -Zbuild-std-features=compiler-builtins-mem
	@echo Built $(KERNEL_ELF)

iso: kernel limine
ifeq ($(OS),Windows_NT)
	$(WSL) bash ./tools/make-iso.sh "$(ISO_DIR)" "$(ISO_NAME)" "$(LIMINE_BIN)" "$(KERNEL_ELF)"
else
	bash ./tools/make-iso.sh "$(ISO_DIR)" "$(ISO_NAME)" "$(LIMINE_BIN)" "$(KERNEL_ELF)"
endif
	@echo Created $(ISO_NAME)

selftest-iso: kernel limine
ifeq ($(OS),Windows_NT)
	$(WSL) env EXTRA_CMDLINE=selftest bash ./tools/make-iso.sh "$(ISO_DIR)" "$(SELFTEST_ISO_NAME)" "$(LIMINE_BIN)" "$(KERNEL_ELF)"
else
	EXTRA_CMDLINE=selftest bash ./tools/make-iso.sh "$(ISO_DIR)" "$(SELFTEST_ISO_NAME)" "$(LIMINE_BIN)" "$(KERNEL_ELF)"
endif
	@echo Created $(SELFTEST_ISO_NAME)

test:
	cargo test --target "$(HOST_TARGET)"

qemu: iso
	$(QEMU) -cdrom "$(ISO_NAME)" -m $(QEMU_MEM) -machine q35 -display $(QEMU_DISPLAY) -nic user,model=e1000 -serial stdio

clean:
	cargo clean
ifeq ($(OS),Windows_NT)
	-$(WSL) rm -rf "$(ISO_DIR)" "$(ISO_NAME)" "$(SELFTEST_ISO_NAME)"
	-if exist .rustv del /q .rustv
else
	rm -rf "$(ISO_DIR)" "$(ISO_NAME)" "$(SELFTEST_ISO_NAME)"
endif
