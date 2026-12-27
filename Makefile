# Convenience targets. The canonical build is `cargo build --release`;
# this Makefile only wraps the AppImage packaging script.
.PHONY: appimage

appimage:
	./packaging/build-appimage.sh
