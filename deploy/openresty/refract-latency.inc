# Include in the public HTTPS server at each ingress, before forwarding to Chicago.
location = /_refract/latency {
    access_log off;
    add_header Cache-Control "no-store" always;
    add_header Access-Control-Allow-Origin "*" always;
    add_header Access-Control-Expose-Headers "X-Refract-Latency" always;
    add_header X-Refract-Latency 1 always;
    return 204;
}

# Cross-origin browser probes use the existing HTTPS image policy.
location = /_refract/latency.gif {
    access_log off;
    add_header Cache-Control "no-store" always;
    add_header Access-Control-Allow-Origin "*" always;
    empty_gif;
}
