<?php
declare(strict_types=1);

/**
 * velors Plugin SDK component.
 * @package velors Plugin SDK
 */

namespace Velors\Attributes;

#[\Attribute(\Attribute::TARGET_METHOD)]
final class Command {
    public function __construct(
        public string $name,
        public string $description = "",
        public string $usage = "",
        public array $aliases = [],
        public ?string $permission = null,
        public array $params = [],
    ) {}
}
