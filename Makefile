# MiniDesignOS build system (Linux / WSL / GitHub Actions)
LIMINE_VERSION ?= 12.12.0
LIMINE_DIR ?= .limine
LIMINE_BIN := $(LIMINE_DIR)/limine-binary
LIMINE_TOOL := $(LIMINE_BIN)/limine
ISO_DIR ?= iso
ISO_NAME ?= MiniDesignOS.iso
KERNEL_ELF := target/x86_64-unknown-none/release/kernel
VERSION := $(shell cat VERSION)

.PHONY: all kernel limine iso test qemu clean selftest

all: kernel iso

limine: $(LIMINE_TOOL)

$(LIMINE_TOOL):
	./tools/fetch-limine.sh $(LIMINE_VERSION) $(LIMINE_DIR)

kernel:
	cargo build --release --target x86_64-unknown-none
	@ls -lh $(KERNEL_ELF)

iso: kernel limine
	./tools/make-iso.sh "$(ISO_DIR)" "$(ISO_NAME)" "$(LIMINE_BIN)" "$(KERNEL_ELF)"
	@ls -lh "$(ISO_NAME)"

HOST_TARGET := $(shell rustc -vV | sed -n 's/^host: //p')

test:
	cargo test --target "$(HOST_TARGET)"

qemu: iso
	qemu-system-x86_64 -cdrom "$(ISO_NAME)" -m 512M -display sdl -serial stdio -no-reboot

clean:
	cargo clean
	rm -rf "$(ISO_DIR)" "$(ISO_NAME)"
