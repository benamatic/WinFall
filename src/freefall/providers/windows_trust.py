"""Native Windows executable and AppX discovery for the ChatGPT plan provider.

The caller never needs administrator permissions. A missing owner, ACL or
unrecognized writable allow entry fails closed, just like the POSIX check.
"""

from __future__ import annotations

import ctypes as c
from ctypes import wintypes as w
from functools import lru_cache
from pathlib import Path

_adv = c.WinDLL("advapi32", use_last_error=True)
_kernel = c.WinDLL("kernel32", use_last_error=True)

_adv.GetNamedSecurityInfoW.argtypes = [w.LPWSTR, w.DWORD, w.DWORD, c.POINTER(c.c_void_p), c.c_void_p, c.POINTER(c.c_void_p), c.c_void_p, c.POINTER(c.c_void_p)]
_adv.GetNamedSecurityInfoW.restype = w.DWORD
_adv.ConvertSidToStringSidW.argtypes = [c.c_void_p, c.POINTER(c.c_void_p)]
_adv.ConvertSidToStringSidW.restype = w.BOOL
_adv.IsValidSid.argtypes = [c.c_void_p]
_adv.IsValidSid.restype = w.BOOL
_adv.GetAce.argtypes = [c.c_void_p, w.DWORD, c.POINTER(c.c_void_p)]
_adv.GetAce.restype = w.BOOL
_adv.OpenProcessToken.argtypes = [w.HANDLE, w.DWORD, c.POINTER(w.HANDLE)]
_adv.OpenProcessToken.restype = w.BOOL
_adv.GetTokenInformation.argtypes = [w.HANDLE, w.DWORD, c.c_void_p, w.DWORD, c.POINTER(w.DWORD)]
_adv.GetTokenInformation.restype = w.BOOL
_kernel.GetCurrentProcess.restype = w.HANDLE
_kernel.CloseHandle.argtypes = [w.HANDLE]
_kernel.LocalFree.argtypes = [c.c_void_p]
_kernel.LocalFree.restype = c.c_void_p

# FILE_WRITE_DATA, APPEND_DATA, WRITE_EA, DELETE_CHILD, WRITE_ATTRIBUTES,
# DELETE, WRITE_DAC, WRITE_OWNER, GENERIC_WRITE and GENERIC_ALL.
_WRITE_RIGHTS = 0x000D0156 | 0x50000000
_TRUSTED_SYSTEM_SIDS = {
    "S-1-5-18",           # Local System
    "S-1-5-32-544",       # Administrators
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464",  # TrustedInstaller
}


def _sid_string(sid: c.c_void_p | int) -> str | None:
    value = c.c_void_p()
    if not sid or not _adv.IsValidSid(sid) or not _adv.ConvertSidToStringSidW(sid, c.byref(value)):
        return None
    try:
        return c.wstring_at(value.value)
    finally:
        _kernel.LocalFree(value)


@lru_cache(maxsize=1)
def _user_sid() -> str | None:
    token = w.HANDLE()
    if not _adv.OpenProcessToken(_kernel.GetCurrentProcess(), 0x0008, c.byref(token)):
        return None
    try:
        size = w.DWORD()
        _adv.GetTokenInformation(token, 1, None, 0, c.byref(size))  # TokenUser
        if not size.value:
            return None
        data = c.create_string_buffer(size.value)
        if not _adv.GetTokenInformation(token, 1, data, size, c.byref(size)):
            return None
        return _sid_string(c.c_void_p.from_buffer(data).value)
    finally:
        _kernel.CloseHandle(token)


def _ace_sid(address: int, kind: int, size: int) -> str | None:
    # Standard allow and callback allow have the SID directly after the mask.
    offset = 8
    if kind in (5, 11):  # object-specific allow/callback allow
        if size < 12:
            return None
        flags = c.c_uint32.from_address(address + 8).value
        if flags & ~3:
            return None
        offset = 12 + (16 if flags & 1 else 0) + (16 if flags & 2 else 0)
    if offset + 8 > size:
        return None
    return _sid_string(address + offset)


def safe_owner(path: Path) -> bool:
    user = _user_sid()
    if not user:
        return False
    trusted = _TRUSTED_SYSTEM_SIDS | {user}
    owner, acl, descriptor = c.c_void_p(), c.c_void_p(), c.c_void_p()
    result = _adv.GetNamedSecurityInfoW(str(path), 1, 0x1 | 0x4, c.byref(owner), None, c.byref(acl), None, c.byref(descriptor))
    if result != 0:
        return False
    try:
        if _sid_string(owner) not in trusted or not acl:
            return False
        # ACL header: revision, reserved, size (WORD), ace count (WORD), reserved.
        count = c.c_uint16.from_address(acl.value + 4).value
        for index in range(count):
            ace = c.c_void_p()
            if not _adv.GetAce(acl, index, c.byref(ace)) or not ace:
                return False
            kind, flags = c.string_at(ace.value, 2)
            size = c.c_uint16.from_address(ace.value + 2).value
            if size < 8:
                return False
            if flags & 0x08:  # INHERIT_ONLY_ACE is not effective on this object.
                continue
            if kind in (0, 4, 5, 9, 11):  # allow ACE variants
                mask = c.c_uint32.from_address(ace.value + 4).value
                if mask & _WRITE_RIGHTS:
                    if kind == 4 or _ace_sid(ace.value, kind, size) not in trusted:
                        return False
        return True
    finally:
        if descriptor:
            _kernel.LocalFree(descriptor)


def codex_package_dirs() -> list[str]:
    """Find the current user's registered OpenAI Store package, not guessed versions."""
    family = "OpenAI.Codex_2p2nqsd0c76g0"
    count, length = w.UINT(), w.UINT()
    packages = _kernel.GetPackagesByPackageFamily
    packages.argtypes = [w.LPCWSTR, c.POINTER(w.UINT), c.POINTER(w.LPWSTR), c.POINTER(w.UINT), w.LPWSTR]
    packages.restype = w.LONG
    result = packages(family, c.byref(count), None, c.byref(length), None)
    if result != 122 or not count.value or not length.value:
        return []
    names = (w.LPWSTR * count.value)()
    buffer = c.create_unicode_buffer(length.value)
    if packages(family, c.byref(count), names, c.byref(length), buffer) != 0:
        return []
    path_for = _kernel.GetPackagePathByFullName
    path_for.argtypes = [w.LPCWSTR, c.POINTER(w.UINT), w.LPWSTR]
    path_for.restype = w.LONG
    found = []
    for name in reversed(sorted(names[:count.value])):
        path_len = w.UINT()
        if path_for(name, c.byref(path_len), None) != 122 or not path_len.value:
            continue
        path = c.create_unicode_buffer(path_len.value)
        if path_for(name, c.byref(path_len), path) == 0:
            found.append(str(Path(path.value) / "app" / "resources"))
    return found
