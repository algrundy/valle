#!/bin/sh
set -eu

if [ -n "${VAPI_PROTO_ROOT:-}" ]; then
	:
elif [ -d ../crates/vapi/proto ]; then
	VAPI_PROTO_ROOT=../crates/vapi/proto
elif [ -d ../vapi/proto ]; then
	VAPI_PROTO_ROOT=../vapi/proto
else
	echo "Could not find vapi/proto. Set VAPI_PROTO_ROOT to its directory." >&2
	exit 1
fi

PROTO_INCLUDE=${PROTO_INCLUDE:-$(pkg-config --variable=includedir protobuf 2>/dev/null || true)}
mkdir -p src/lib/api/gen

if [ -n "$PROTO_INCLUDE" ]; then
	protoc -I "$VAPI_PROTO_ROOT" -I "$PROTO_INCLUDE" \
		--plugin=protoc-gen-es=./node_modules/.bin/protoc-gen-es \
		--es_out=src/lib/api/gen --es_opt=target=ts \
		"$VAPI_PROTO_ROOT/valle/v1/vapi.proto" \
		"$VAPI_PROTO_ROOT/valle/v1/composer.proto"
else
	protoc -I "$VAPI_PROTO_ROOT" \
		--plugin=protoc-gen-es=./node_modules/.bin/protoc-gen-es \
		--es_out=src/lib/api/gen --es_opt=target=ts \
		"$VAPI_PROTO_ROOT/valle/v1/vapi.proto" \
		"$VAPI_PROTO_ROOT/valle/v1/composer.proto"
fi
