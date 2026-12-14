#include <hyprland/src/Compositor.hpp>
#include <hyprland/src/desktop/state/FocusState.hpp>
#include <hyprland/src/desktop/state/ViewState.hpp>
#include <hyprland/src/desktop/view/WLSurface.hpp>
#include <hyprland/src/desktop/view/window/Window.hpp>
#include <hyprland/src/devices/IKeyboard.hpp>
#include <hyprland/src/helpers/time/Time.hpp>
#include <hyprland/src/managers/SeatManager.hpp>
#include <hyprland/src/managers/SessionLockManager.hpp>
#include <hyprland/src/managers/input/InputManager.hpp>
#include <hyprland/src/output/Monitor.hpp>
#include <hyprland/src/plugins/HookSystem.hpp>
#include <hyprland/src/plugins/PluginAPI.hpp>
#include <hyprland/src/protocols/XDGShell.hpp>
#include <hyprland/src/protocols/core/Compositor.hpp>
#include <hyprland/src/protocols/core/DataDevice.hpp>
#include <hyprland/src/protocols/core/Seat.hpp>
#include <hyprland/src/render/Renderer.hpp>

#include <algorithm>
#include <dlfcn.h>
#include <stdexcept>

extern "C" int wu_tick(void*);
extern "C" void wu_reset();
struct Target {
    PHLWINDOW window;
    SP<CWLSurfaceResource> surface, hit;
    SP<CWLSeatResource> seat;
    SP<CWLPointerResource> pointer;
    SP<CWLKeyboardResource> keyboard;
    size_t cursor = 0;
    ~Target();
};
struct View {
    double box[4];
    bool focused, blocked, multiple, visible;
};
extern "C" void* wu_listen(wl_event_loop*, const char*);
extern "C" void wu_close(void*);
extern "C" size_t wu_run(Target*, const char*, size_t, char*);

namespace {
CFunctionHook* serialHook = nullptr;
CFunctionHook* popupHook = nullptr;
CFunctionHook* dragHook = nullptr;
HANDLE pluginHandle = nullptr;
CWLSeatResource* deliveringTo = nullptr;
std::vector<WP<CWLSurfaceResource>> backgroundSurfaces;

wl_event_source* frameTimer = nullptr;
void* server = nullptr;

bool hasPrimaryFocus(wl_client* client) {
    const auto& state = g_pSeatManager->m_state;
    for (const auto& focus : {state.pointerFocus, state.keyboardFocus, state.touchFocus}) {
        if (const auto surface = focus.lock(); surface && surface->client() == client)
            return true;
    }
    const auto surface = Desktop::focusState()->surface();
    return surface && surface->client() == client;
}

bool controlledInBackground(wl_client* client) {
    return !hasPrimaryFocus(client) && std::ranges::any_of(backgroundSurfaces, [client](const auto& weak) {
        const auto candidate = weak.lock();
        return candidate && candidate->client() == client;
    });
}

uint32_t nextSerial(CSeatManager* manager, SP<CWLSeatResource> seat, bool enter) {
    if (deliveringTo && seat.get() == deliveringTo)
        return wl_display_next_serial(g_pCompositor->m_wlDisplay);
    using Original = uint32_t (*)(CSeatManager*, SP<CWLSeatResource>, bool);
    return reinterpret_cast<Original>(serialHook->m_original)(manager, std::move(seat), enter);
}

void popupGrab(CXDGShellProtocol* protocol, SP<CXDGPopupResource> popup) {
    if (const auto xdg = popup->m_surface.lock()) {
        if (const auto surface = xdg->m_surface.lock(); surface && controlledInBackground(surface->client()))
            return;
    }
    using Original = void (*)(CXDGShellProtocol*, SP<CXDGPopupResource>);
    reinterpret_cast<Original>(popupHook->m_original)(protocol, std::move(popup));
}

void startDrag(CWLDataDeviceProtocol* protocol, WP<CWLDataSourceResource> source,
               SP<CWLSurfaceResource> icon, SP<CWLSurfaceResource> origin) {
    if (origin && controlledInBackground(origin->client())) {
        if (const auto drag = source.lock())
            drag->cancelled();
        return;
    }
    using Original = void (*)(CWLDataDeviceProtocol*, WP<CWLDataSourceResource>,
                              SP<CWLSurfaceResource>, SP<CWLSurfaceResource>);
    reinterpret_cast<Original>(dragHook->m_original)(protocol, std::move(source), std::move(icon), std::move(origin));
}

CFunctionHook* installHook(HANDLE owner, const std::string& symbol, const void* replacement) {
    const auto address = dlsym(RTLD_DEFAULT, symbol.c_str());
    if (!address)
        throw std::runtime_error("Wayland Use could not find a required seat guard.");
    const auto hook = HyprlandAPI::createFunctionHook(owner, address, replacement);
    if (!hook)
        throw std::runtime_error("Wayland Use could not install a seat guard.");
    if (!hook->hook()) {
        HyprlandAPI::removeFunctionHook(owner, hook);
        throw std::runtime_error("Wayland Use could not install a seat guard.");
    }
    return hook;
}


void unload() {
    if (server) wu_close(server);
    server = nullptr;
    if (frameTimer) wl_event_source_remove(frameTimer);
    frameTimer = nullptr;
    wu_reset();
    for (auto hook : {dragHook, popupHook, serialHook})
        if (hook) HyprlandAPI::removeFunctionHook(pluginHandle, hook);
    dragHook = popupHook = serialHook = nullptr;
    backgroundSurfaces.clear();
}

PHLWINDOW findWindow(uint64_t id) {
    for (const auto& w : Desktop::viewState()->windows())
        if (Desktop::View::validMapped(w) && w->metadata().stableID() == id) return w;
    return {};
}

template <class T> bool next(Target& t, const std::vector<WP<T>>& list, SP<T>& resource) {
    while (t.cursor < list.size()) {
        resource = list[t.cursor++].lock();
        if (resource && resource->good()) return true;
    }
    return false;
}
}

Target::~Target() { deliveringTo = nullptr; }

extern "C" {
size_t wu_dispatch(const char* data, size_t len, char* reply) {
    Target target;
    return wu_run(&target, data, len, reply);
}

bool wu_bind(Target& t, uint64_t id, uintptr_t address, int pid, View& view) {
    using Desktop::View::IGeometric;
    auto w = findWindow(id);
    if (!w || uintptr_t(w.get()) != address || w->backend().pid() != pid ||
        w->backend().isX11() || !w->acceptsInput() || !w->wlSurface()) return false;
    t.window = w;
    t.surface = w->wlSurface()->resource();
    auto monitor = w->m_monitor.lock();
    if (!t.surface || !monitor || !(monitor->m_scale > 0)) return false;
    auto client = t.surface->client();
    t.seat = g_pSeatManager->seatResourceForClient(client);
    if (!t.seat) return false;
    const auto pos = w->position(IGeometric::GEOMETRIC_GOAL);
    const auto size = (w->size(IGeometric::GEOMETRIC_CURRENT) * monitor->m_scale).round() / monitor->m_scale;
    view = {{pos.x, pos.y, size.x, size.y},
        Desktop::focusState()->window() == w || hasPrimaryFocus(client),
        g_pSessionLockManager->isSessionLocked() || g_pInputManager->hasHeldButtons() ||
        g_pInputManager->isConstrained() || g_pInputManager->isLocked() || g_pSeatManager->m_seatGrab ||
        (PROTO::data && PROTO::data->dndActive()),
        std::ranges::any_of(Desktop::viewState()->windows(), [&](const auto& other) {
            return other != w && Desktop::View::validMapped(other) && other->backend().pid() == pid;
        }), g_pHyprRenderer->shouldRenderWindow(w)};
    return true;
}

bool wu_frame(uint64_t id) {
    const auto w = findWindow(id);
    if (!w || !w->wlSurface() || g_pSessionLockManager->isSessionLocked() ||
        g_pHyprRenderer->shouldRenderWindow(w)) return false;
    const auto root = w->wlSurface()->resource();
    if (!root) return false;
    root->breadthfirst([](SP<CWLSurfaceResource> s, const Vector2D&, void*) {
        s->presentFeedback(Time::steadyNow(), nullptr, true);
    }, nullptr);
    return true;
}

bool wu_timer(int ms) { return wl_event_source_timer_update(frameTimer, ms) == 0; }

void wu_begin(Target& t) {
    std::erase_if(backgroundSurfaces, [](const auto& w) { return w.expired(); });
    if (std::ranges::none_of(backgroundSurfaces, [&](const auto& w) { return w.lock() == t.surface; }))
        backgroundSurfaces.emplace_back(t.surface);
    deliveringTo = t.seat.get();
}

bool wu_hit(Target& t, double x, double y, double* point) {
    Vector2D local;
    const auto hit = Desktop::viewState()->hitTest().windowSurfaceAt({x,y}, t.window, local);
    if (!hit || hit->client() != t.surface->client() || (t.hit && hit != t.hit)) return false;
    t.hit = hit;
    point[0] = local.x;
    point[1] = local.y;
    return true;
}

bool wu_pointer(Target& t) { return next(t, t.seat->m_pointers, t.pointer); }
void wu_enter(Target& t, double x, double y) { t.pointer->sendEnter(t.hit, {x,y}); }
void wu_motion(Target& t, uint32_t ms, double x, double y) { t.pointer->sendMotion(ms, {x,y}); }
void wu_button(Target& t, uint32_t ms, uint32_t code, bool down) {
    t.pointer->sendButton(ms, code, down ? WL_POINTER_BUTTON_STATE_PRESSED : WL_POINTER_BUTTON_STATE_RELEASED);
}
void wu_sync(Target& t) { t.pointer->sendFrame(); }
void wu_leave(Target& t) { t.pointer->sendLeave(); }
void wu_axis(Target& t, uint32_t ms, bool horizontal, int value) {
    auto axis = horizontal ? WL_POINTER_AXIS_HORIZONTAL_SCROLL : WL_POINTER_AXIS_VERTICAL_SCROLL;
    t.pointer->sendAxisSource(WL_POINTER_AXIS_SOURCE_WHEEL);
    t.pointer->sendAxisRelativeDirection(axis, WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL);
    if (t.pointer->version() >= 8) t.pointer->sendAxisValue120(axis, value * 120);
    else t.pointer->sendAxisDiscrete(axis, value);
    t.pointer->sendAxis(ms, axis, value * 15);
}

xkb_keymap* wu_keymap(uint32_t* group) {
    auto keyboard = g_pSeatManager->m_keyboard.lock();
    if (!keyboard || !keyboard->m_xkbKeymap || !keyboard->m_xkbState) return nullptr;
    *group = xkb_state_serialize_layout(keyboard->m_xkbState, XKB_STATE_LAYOUT_EFFECTIVE);
    return keyboard->m_xkbKeymap;
}
bool wu_keyboard(Target& t) { return next(t, t.seat->m_keyboards, t.keyboard); }
void wu_focus(Target& t) { wl_array empty{}; t.keyboard->sendEnter(t.surface, &empty); }
void wu_mods(Target& t, uint32_t depressed, uint32_t latched, uint32_t locked, uint32_t group) {
    t.keyboard->sendMods(depressed, latched, locked, group);
}
void wu_key(Target& t, uint32_t ms, uint32_t code, bool down) {
    t.keyboard->sendKey(ms, code, down ? WL_KEYBOARD_KEY_STATE_PRESSED : WL_KEYBOARD_KEY_STATE_RELEASED);
}
void wu_blur(Target& t) { t.keyboard->sendLeave(); }
}

APICALL EXPORT std::string PLUGIN_API_VERSION() {
    return HYPRLAND_API_VERSION;
}

APICALL EXPORT PLUGIN_DESCRIPTION_INFO PLUGIN_INIT(HANDLE handle) {
    if (std::string{__hyprland_api_get_hash()} != std::string{__hyprland_api_get_client_hash()})
        throw std::runtime_error("Wayland Use needs headers matching the running Hyprland ABI.");
    if (!g_pCompositor || !g_pSeatManager || !g_pInputManager || !g_pSessionLockManager || !g_pHyprRenderer)
        throw std::runtime_error("Wayland Use cannot access the running compositor.");
    pluginHandle = handle;
    try {
        frameTimer = wl_event_loop_add_timer(g_pCompositor->m_wlEventLoop, wu_tick, nullptr);
        if (!frameTimer)
            throw std::runtime_error("Wayland Use could not create a frame timer.");
        serialHook = installHook(handle, "_ZN12CSeatManager10nextSerialEN9Hyprutils6Memory14CSharedPointerI15CWLSeatResourceEEb",
                                 reinterpret_cast<const void*>(&nextSerial));
        popupHook = installHook(handle, "_ZN17CXDGShellProtocol14addOrStartGrabEN9Hyprutils6Memory14CSharedPointerI17CXDGPopupResourceEE",
                                reinterpret_cast<const void*>(&popupGrab));
        dragHook = installHook(handle, "_ZN21CWLDataDeviceProtocol12initiateDragEN9Hyprutils6Memory12CWeakPointerI21CWLDataSourceResourceEENS1_14CSharedPointerI18CWLSurfaceResourceEES7_",
                                reinterpret_cast<const void*>(&startDrag));
        server = wu_listen(g_pCompositor->m_wlEventLoop, g_pCompositor->m_instancePath.c_str());
        if (!server)
            throw std::runtime_error("Wayland Use could not open the session input socket.");
    } catch (...) {
        unload();
        throw;
    }
    return {"wayland-use", "Window-targeted input for Wayland Use", "Wayland Use contributors", WU_VERSION};
}

APICALL EXPORT void PLUGIN_EXIT() {
    unload();
}
