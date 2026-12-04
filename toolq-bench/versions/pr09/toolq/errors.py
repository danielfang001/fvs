class QueueFull(Exception):
    """Raised by submit when the queue already holds max_pending waiting tasks."""
