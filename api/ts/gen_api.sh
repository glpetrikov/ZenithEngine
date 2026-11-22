#!/bin/sh
cd "$(dirname "$0")"
npx @bytecodealliance/jco types ../wit --world-name script -o types
