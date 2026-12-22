# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

"""Errors, one class per answer a caller can act on."""

# === Imports === #

from __future__ import annotations

import grpc

# === Public Exports === #

__all__ = [
    "AuthenticationError",
    "DeniedError",
    "Error",
    "InvalidArgumentError",
    "NotFoundError",
    "NotServedError",
    "RefusedError",
    "UnavailableError",
    "translate",
]

# === Classes === #


class Error(Exception):
    """Any error the graph or the connection reports."""


class NotFoundError(Error, LookupError):
    """No live page, block or file has the id."""


class RefusedError(Error):
    """The graph refused the edit, such as a duplicate title or a move into the block's own subtree."""


class DeniedError(Error, PermissionError):
    """The graph is read-only, or the principal is not allowed, such as ``local``."""


class InvalidArgumentError(Error, ValueError):
    """The request was malformed, such as an id that is not a UUID."""


class AuthenticationError(Error):
    """The token was missing or wrong."""


class UnavailableError(Error, ConnectionError):
    """The server could not be reached, or its graph is closed."""


class NotServedError(UnavailableError):
    """Nothing serves the graph: open it in the app, or run ``kastalia serve`` on it."""


# === Public Functions === #


def translate(error: grpc.RpcError) -> Error:
    """The SDK error for a gRPC error."""
    code = error.code()  # type: ignore[attr-defined]
    if code == grpc.StatusCode.UNIMPLEMENTED:
        return Error("the graph is served by an older Kastalia than this package needs; update the app")
    message = error.details() or str(code)  # type: ignore[attr-defined]
    kind = {
        grpc.StatusCode.NOT_FOUND: NotFoundError,
        grpc.StatusCode.FAILED_PRECONDITION: RefusedError,
        grpc.StatusCode.PERMISSION_DENIED: DeniedError,
        grpc.StatusCode.INVALID_ARGUMENT: InvalidArgumentError,
        grpc.StatusCode.UNAUTHENTICATED: AuthenticationError,
        grpc.StatusCode.UNAVAILABLE: UnavailableError,
    }.get(code, Error)
    return kind(message)
