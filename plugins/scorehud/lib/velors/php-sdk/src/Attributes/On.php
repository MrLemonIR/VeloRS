<?php
declare(strict_types=1);

/**
 * velors Plugin SDK component.
 * @package velors Plugin SDK
 */

namespace Velors\Attributes;

#[\Attribute(\Attribute::TARGET_METHOD)]
final class On {
    public function __construct(
        public string $event,
        public string $phase = "before",
        public string $priority = "normal",
        public bool $ignoreCancelled = false,
    ) {}
}
