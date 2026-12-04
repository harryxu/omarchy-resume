#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <systemd/sd-bus.h>
#include <systemd/sd-event.h>
#include <sys/epoll.h>
#include <unistd.h>

static const char manager_path[] = "/org/freedesktop/login1";
static const char manager_interface[] = "org.freedesktop.login1.Manager";

static int inhibit(sd_bus_message *request, void *data, sd_bus_error *error) {
    const char *what, *who, *why, *mode;
    int status = sd_bus_message_read(request, "ssss", &what, &who, &why, &mode);
    if (status < 0)
        return status;
    if (strcmp(what, "shutdown") != 0 || strcmp(mode, "delay") != 0)
        return sd_bus_error_set_const(error, SD_BUS_ERROR_INVALID_ARGS, "expected a shutdown delay inhibitor");

    int fd = open("/dev/null", O_RDONLY | O_CLOEXEC);
    if (fd < 0)
        return sd_bus_error_set_errnof(error, errno, "could not open a test inhibitor fd");
    status = sd_bus_reply_method_return(request, "h", fd);
    close(fd);
    if (status >= 0)
        puts("inhibited");
    return status;
}

static const sd_bus_vtable manager_vtable[] = {
    SD_BUS_VTABLE_START(0),
    SD_BUS_METHOD("Inhibit", "ssss", "h", inhibit, SD_BUS_VTABLE_UNPRIVILEGED),
    SD_BUS_SIGNAL("PrepareForShutdown", "b", 0),
    SD_BUS_VTABLE_END
};

/* The test sends one byte per signal, over this process's private stdin. */
static int control(sd_event_source *source, int fd, uint32_t events, void *data) {
    char command;
    if (read(fd, &command, 1) != 1)
        return sd_event_exit(sd_event_source_get_event(source), 0);
    return sd_bus_emit_signal(data, manager_path, manager_interface,
                              "PrepareForShutdown", "b", command == '1');
}

int main(void) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    sd_bus *bus = NULL;
    sd_event *event = NULL;
    sd_bus_slot *slot = NULL;
    int status;
    if ((status = sd_event_new(&event)) >= 0 &&
        (status = sd_bus_open_user(&bus)) >= 0 &&
        (status = sd_bus_attach_event(bus, event, 0)) >= 0 &&
        (status = sd_bus_add_object_vtable(bus, &slot, manager_path, manager_interface, manager_vtable, NULL)) >= 0 &&
        (status = sd_bus_request_name(bus, "org.freedesktop.login1", 0)) >= 0 &&
        (status = sd_event_add_io(event, NULL, STDIN_FILENO, EPOLLIN, control, bus)) >= 0) {
        puts("ready");
        status = sd_event_loop(event);
    }
    sd_bus_slot_unref(slot);
    sd_bus_flush_close_unref(bus);
    sd_event_unref(event);
    if (status < 0)
        fprintf(stderr, "logind fixture: %s\n", strerror(-status));
    return status < 0;
}
