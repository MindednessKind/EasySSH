package main

import (
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"github.com/jlaffaye/ftp"
	"github.com/pkg/sftp"
	"io"
	"os"
	"path"
	"path/filepath"
	"sort"
	"strings"
	"sync/atomic"
	"time"
)

type entry struct {
	name         string
	dir, blocked bool
	size         int64
}
type storage struct {
	sftp *sftp.Client
	ftp  *ftp.ServerConn
}

func (store storage) local() bool { return store.sftp == nil && store.ftp == nil }
func (store storage) join(dir, name string) string {
	if store.local() {
		return filepath.Join(dir, name)
	}
	return path.Join(dir, name)
}
func safeName(name string) bool {
	return name != "." && name != ".." && name != "" && clean(name) == name && !strings.ContainsAny(name, `/\:*?"<>|`) && filepath.IsLocal(name) && strings.TrimRight(name, ". ") == name
}
func (store storage) list(dir string) ([]entry, error) {
	var items []entry
	if clean(dir) != dir {
		return nil, errors.New("无效路径")
	}
	if store.ftp != nil {
		files, err := store.ftp.List(dir)
		if err != nil {
			return nil, err
		}
		for _, file := range files {
			if file.Name == "." || file.Name == ".." {
				continue
			}
			items = append(items, entry{file.Name, file.Type == ftp.EntryTypeFolder, file.Type == ftp.EntryTypeLink || !safeName(file.Name), int64(file.Size)})
		}
	} else {
		var files []os.FileInfo
		var err error
		if store.local() {
			entries, readErr := os.ReadDir(dir)
			if readErr != nil {
				return nil, readErr
			}
			for _, item := range entries {
				info, statErr := item.Info()
				if statErr != nil {
					items = append(items, entry{name: item.Name(), blocked: true})
					continue
				}
				files = append(files, info)
			}
		} else {
			files, err = store.sftp.ReadDir(dir)
			if err != nil {
				return nil, err
			}
		}
		for _, file := range files {
			items = append(items, entry{file.Name(), file.IsDir(), !safeName(file.Name()) || !file.IsDir() && !file.Mode().IsRegular(), file.Size()})
		}
	}
	sort.Slice(items, func(left, right int) bool {
		if items[left].dir != items[right].dir {
			return items[left].dir
		}
		return strings.ToLower(items[left].name) < strings.ToLower(items[right].name)
	})
	return items, nil
}
func (store storage) mkdir(name string) error {
	if store.local() {
		return os.Mkdir(name, 0755)
	}
	if store.ftp != nil {
		return store.ftp.MakeDir(name)
	}
	return store.sftp.Mkdir(name)
}
func (store storage) rename(from, to string) error {
	if store.local() {
		return os.Rename(from, to)
	}
	if store.ftp != nil {
		return store.ftp.Rename(from, to)
	}
	if _, ok := store.sftp.HasExtension("posix-rename@openssh.com"); ok {
		return store.sftp.PosixRename(from, to)
	}
	return store.sftp.Rename(from, to)
}
func (store storage) remove(name string, dir bool) error {
	if store.local() {
		return os.Remove(name)
	}
	if store.ftp != nil {
		if dir {
			return store.ftp.RemoveDir(name)
		}
		return store.ftp.Delete(name)
	}
	if dir {
		return store.sftp.RemoveDirectory(name)
	}
	return store.sftp.Remove(name)
}
func (store storage) open(name string) (io.ReadCloser, error) {
	if store.local() {
		return os.Open(name)
	}
	if store.ftp != nil {
		return store.ftp.Retr(name)
	}
	return store.sftp.Open(name)
}
func (store storage) write(name string, reader io.Reader) error {
	if store.ftp != nil {
		return store.ftp.Stor(name, reader)
	}
	var file io.WriteCloser
	var err error
	flags := os.O_CREATE | os.O_EXCL | os.O_WRONLY
	if store.local() {
		file, err = os.OpenFile(name, flags, 0600)
	} else {
		file, err = store.sftp.OpenFile(name, flags)
	}
	if err != nil {
		return err
	}
	_, copyErr := io.Copy(file, reader)
	return errors.Join(copyErr, file.Close())
}

type progress struct {
	name    string
	total   int64
	start   time.Time
	written atomic.Int64
}
type transfer struct {
	ctx       context.Context
	from, to  storage
	current   atomic.Pointer[progress]
	overwrite bool
}
type countingReader struct {
	ctx      context.Context
	source   io.Reader
	progress *progress
}

func (reader countingReader) Read(buffer []byte) (int, error) {
	if reader.ctx.Err() != nil {
		return 0, cancelled
	}
	count, err := reader.source.Read(buffer)
	reader.progress.written.Add(int64(count))
	return count, err
}
func (job *transfer) copy(source, dest string, items []entry, depth int) error {
	if depth > 128 {
		return errors.New("目录层级过深")
	}
	if job.ctx.Err() != nil {
		return cancelled
	}
	existing, err := job.to.list(dest)
	if err != nil {
		return err
	}
	names := map[string]entry{}
	for _, item := range existing {
		names[strings.ToLower(item.name)] = item
	}
	for _, item := range items {
		if job.ctx.Err() != nil {
			return cancelled
		}
		if item.blocked || !safeName(item.name) {
			return fmt.Errorf("无法传输链接或不兼容文件名 %s", clean(item.name))
		}
		key := strings.ToLower(item.name)
		old, exists := names[key]
		if exists && (old.blocked || !job.overwrite || item.dir != old.dir || old.name != item.name) {
			return fmt.Errorf("目标冲突，已停止 %s", item.name)
		}
		names[key] = entry{blocked: true}
		input, output := job.from.join(source, item.name), job.to.join(dest, item.name)
		if item.dir {
			if !exists {
				if err := job.to.mkdir(output); err != nil {
					return err
				}
			}
			children, err := job.from.list(input)
			if err != nil {
				return err
			}
			if err = job.copy(input, output, children, depth+1); err != nil {
				return err
			}
			continue
		}
		meter := &progress{name: item.name, total: item.size, start: time.Now()}
		job.current.Store(meter)
		reader, err := job.from.open(input)
		if err != nil {
			return err
		}
		temporary := job.to.join(dest, ".easyssh-"+rand.Text()+".part")
		err = job.to.write(temporary, countingReader{job.ctx, reader, meter})
		err = errors.Join(err, reader.Close())
		if job.ctx.Err() != nil {
			err = cancelled
		}
		if err == nil && meter.written.Load() != item.size {
			err = errors.New("文件大小发生变化，已停止传输")
		}
		if err == nil {
			err = job.to.rename(temporary, output)
		}
		if err != nil {
			job.to.remove(temporary, false)
			return err
		}
	}
	return nil
}
