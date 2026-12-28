"""Home Assistant config entry lifecycle for a laptop connection."""

from __future__ import annotations

import asyncio
from collections.abc import Callable, Mapping
from contextlib import suppress
from ipaddress import IPv4Address
from typing import Any

from aiohttp import ClientSession, DummyCookieJar, Fingerprint
from homeassistant.components.zeroconf import async_get_instance
from homeassistant.config_entries import ConfigEntry
from homeassistant.const import CONF_HOST, CONF_PORT, CONF_TOKEN
from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers import device_registry as dr
from homeassistant.helpers.aiohttp_client import async_create_clientsession
from zeroconf import AddressResolverIPv4, IPVersion

from .client import (
    AuthenticationFailed,
    ConnectionFailed,
    Identity,
    LaptopClient,
    endpoint,
    instance_label,
    reject_redirect,
)
from .const import (
    CONF_DEVICE_NAME,
    CONF_SERVER_FINGERPRINT,
    DOMAIN,
    DEFAULT_DEVICE_NAME,
)


class Runtime:
    """Share one local push client across every entity for this laptop."""

    def __init__(self, hass: HomeAssistant, session: ClientSession, client: LaptopClient) -> None:
        self.hass = hass
        self.client = client
        self._session = session
        self._listeners: set[Callable[[], None]] = set()
        self._task: asyncio.Task[None] | None = None
        self.client.on_change = self._notify

    @callback
    def subscribe(self, listener: Callable[[], None]) -> Callable[[], None]:
        """Add an event-loop listener."""
        self._listeners.add(listener)
        return lambda: self._listeners.discard(listener)

    @callback
    def _notify(self) -> None:
        for listener in tuple(self._listeners):
            listener()

    @callback
    def start(self, entry: PCManagerEntry) -> None:
        """Start the background receive and reconnect loop."""
        self._task = entry.async_create_background_task(
            self.hass, self._listen(entry), "Koba PC Manager local push"
        )

    async def connect(self, entry: PCManagerEntry) -> None:
        """Connect to the configured identity and synchronize the device registry."""
        config = self.hass.config
        self.client.instance = instance_label(
            config.location_name, config.external_url, config.internal_url
        )
        original = entry.data
        address = await self.client.connect_saved(entry.unique_id, self._resolve_address)
        if address is not None:
            if entry.data is not original or entry.disabled_by:
                raise ConnectionFailed("Connection settings changed during address recovery")
            self.hass.config_entries.async_update_entry(
                entry, data={**original, CONF_HOST: address}
            )
        identity = self.client.identity
        if identity is None:
            raise ConnectionFailed("Laptop identity is unavailable")
        previous = entry.data.get(CONF_DEVICE_NAME, DEFAULT_DEVICE_NAME)
        if entry.data.get(CONF_DEVICE_NAME) != identity.name:
            title = identity.name if entry.title == previous else entry.title
            self.hass.config_entries.async_update_entry(
                entry, title=title, data={**entry.data, CONF_DEVICE_NAME: identity.name}
            )
        self._sync_device(entry, identity)

    async def _resolve_address(self, name: str) -> IPv4Address | None:
        """Ask for this connection only, using the existing Home Assistant mDNS sockets."""
        resolver = AddressResolverIPv4(name)
        try:
            zeroconf = await async_get_instance(self.hass)
            if not await resolver.async_request(zeroconf, 2000):
                return None
        except (OSError, TimeoutError):
            return None
        for raw in resolver.parsed_addresses(IPVersion.V4Only):
            address = IPv4Address(raw)
            if (address.is_private and not address.is_loopback and not address.is_link_local
                    and address.packed[0] != 0 and not address.is_reserved):
                return address
        return None

    @callback
    def _sync_device(self, entry: PCManagerEntry, identity: Identity) -> None:
        registry = dr.async_get(self.hass)
        device = registry.async_get_or_create(
            config_entry_id=entry.entry_id,
            identifiers={(DOMAIN, identity.device_id)},
            name=identity.name,
        )
        # A MAC is a hint for DHCP discovery. Never merge two registry devices by MAC.
        if identity.mac_address is not None:
            connection = (dr.CONNECTION_NETWORK_MAC, identity.mac_address)
            if connection not in device.connections and registry.async_get_device(
                connections={connection}
            ) is None:
                registry.async_update_device(device.id, merge_connections={connection})

    async def _listen(self, entry: PCManagerEntry) -> None:
        delay = 1
        while True:
            try:
                if self.client.snapshot is None:
                    await self.connect(entry)
                    delay = 1
                await self.client.listen()
            except AuthenticationFailed:
                entry.async_start_reauth(self.hass)
                return
            except ConnectionFailed:
                pass
            finally:
                await self.client.disconnect()
            await asyncio.sleep(delay)
            delay = min(delay * 2, 30)

    async def close(self) -> None:
        """Close the connection and release its task and borrowed connector."""
        if self._task is not None:
            self._task.cancel()
            with suppress(asyncio.CancelledError):
                await self._task
            self._task = None
        await self.client.disconnect()
        self._session.detach()


PCManagerEntry = ConfigEntry[Runtime]


async def make_runtime(hass: HomeAssistant, data: Mapping[str, Any]) -> Runtime:
    """Build a session restricted to the configured TLS endpoint."""
    url = endpoint(data[CONF_HOST], data[CONF_PORT])
    fingerprint = data.get(CONF_SERVER_FINGERPRINT)
    if not isinstance(fingerprint, str) or len(fingerprint) != 64:
        raise ValueError("Missing or invalid server fingerprint")
    tls = Fingerprint(bytes.fromhex(fingerprint))
    session = async_create_clientsession(
        hass,
        auto_cleanup=False,
        middlewares=(reject_redirect,),
        cookie_jar=DummyCookieJar(),
    )
    return Runtime(hass, session, LaptopClient(session, url, data[CONF_TOKEN], tls))
